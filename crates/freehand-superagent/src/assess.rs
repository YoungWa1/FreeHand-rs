//! Rule matching + model assessment (§5.3): one tool-less model call that answers, per enabled rule, whether the
//! candidate matches. The client is the existing `freehand-agent::send_client::build_client_with_auth` (so the
//! provider, auth.json and routing pool are shared with a normal session); a reply that is not valid JSON is
//! retried once and otherwise returned as an error (`unavailable` after the third effect attempt).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use serde_json::{json, Value};

use crate::config::SuperAgentConfig;
use crate::policy::Rule;

#[derive(Debug, Clone)]
pub struct AssessInput {
    pub rules: Vec<Rule>,
    pub trigger_summary: String,
    pub thread_context: Vec<String>,
    pub repo_context: Vec<String>,
    /// Extra assessment instructions from the panel Prompts setting (appended before the output contract).
    pub extra: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assessment {
    /// Rule ids the assessor says this candidate matches (intersected with enabled rules later).
    pub matched_rules: Vec<String>,
    pub verdict: String,
    pub intent: String,
}

/// The model boundary. `Send + Sync` like `ModelClient`; the result future is boxed so the trait stays object-safe.
pub trait Assessor: Send + Sync {
    fn assess<'a>(
        &'a self,
        input: &'a AssessInput,
    ) -> Pin<Box<dyn Future<Output = Result<Assessment, String>> + Send + 'a>>;
}

/// Prompt sent to the assessor: enabled rules, candidate, recent Thread context, repo glimpse, JSON contract.
pub fn build_prompt(input: &AssessInput) -> String {
    let mut text = String::from(
        "你是 SuperAgent 的评估器。只做判断，不执行工作，不使用任何工具。\n\
对下面每一条启用的规则给出是否命中的判断，然后给出总体 verdict。\n\n## 启用的规则\n",
    );
    if input.rules.is_empty() {
        text.push_str("（没有任何启用的规则）\n");
    }
    for rule in &input.rules {
        text.push_str(&format!(
            "- {}：{}｜何时：{}｜说明：{}\n",
            rule.id, rule.title, rule.when, rule.instructions
        ));
    }
    text.push_str("\n## 候选请求\n");
    text.push_str(&input.trigger_summary);
    text.push_str("\n\n## 线程最近上下文\n");
    if input.thread_context.is_empty() {
        text.push_str("（无）\n");
    }
    for item in &input.thread_context {
        text.push_str(&format!("- {item}\n"));
    }
    text.push_str("\n## 仓库上下文（只读一瞥）\n");
    if input.repo_context.is_empty() {
        text.push_str("（无）\n");
    }
    for item in &input.repo_context {
        text.push_str(&format!("- {item}\n"));
    }
    if !input.extra.trim().is_empty() {
        text.push_str("\n## 附加评估要求（来自提示词设置）\n");
        text.push_str(input.extra.trim());
        text.push('\n');
    }
    text.push_str(
        "\n## 输出契约\n只输出一个 JSON 对象，不要代码围栏、不要解释：\n\
{\"decisions\":[{\"rule\":\"<规则 id>\",\"matched\":true|false,\"why\":\"一句理由\"}],\"verdict\":\"accept|ignore\",\"intent\":\"clear|unclear\"}\n\
每条启用规则都必须有一条 decisions；至少一条 matched=true 且 verdict=accept 才表示建议接受；拿不准时 verdict 用 ignore。\n",
    );
    text
}

/// Parse the assessor's JSON (optionally wrapped in one code fence) into [`Assessment`].
pub fn parse_assessment(text: &str) -> Result<Assessment, String> {
    let trimmed = text.trim();
    let body = strip_fence(trimmed);
    let (Some(start), Some(end)) = (body.find('{'), body.rfind('}')) else {
        return Err("assessment reply contains no JSON object".to_string());
    };
    if end < start {
        return Err("assessment reply JSON is malformed".to_string());
    }
    let value: Value = serde_json::from_str(&body[start..=end]).map_err(|error| format!("assessment JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "assessment is not a JSON object".to_string())?;
    let verdict = object
        .get("verdict")
        .and_then(Value::as_str)
        .ok_or_else(|| "assessment.verdict is missing".to_string())?
        .to_string();
    if !matches!(verdict.as_str(), "accept" | "ignore") {
        return Err(format!("assessment.verdict `{verdict}` is not accept|ignore"));
    }
    let intent = object
        .get("intent")
        .and_then(Value::as_str)
        .unwrap_or("unclear")
        .to_string();
    let decisions = object
        .get("decisions")
        .and_then(Value::as_array)
        .ok_or_else(|| "assessment.decisions is missing or not an array".to_string())?;
    let mut matched_rules = Vec::new();
    for entry in decisions {
        let Some(rule) = entry.get("rule").and_then(Value::as_str) else {
            return Err("assessment decision has no rule id".to_string());
        };
        let Some(matched) = entry.get("matched").and_then(Value::as_bool) else {
            return Err(format!("assessment decision for `{rule}` has no boolean matched"));
        };
        if matched && !matched_rules.iter().any(|seen| seen == rule) {
            matched_rules.push(rule.to_string());
        }
    }
    Ok(Assessment {
        matched_rules,
        verdict,
        intent,
    })
}

fn strip_fence(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("```") else {
        return text;
    };
    let rest = rest.strip_prefix("json").unwrap_or(rest);
    let rest = rest.trim_start_matches('\n');
    rest.strip_suffix("```").unwrap_or(rest).trim()
}

/// Plain text of a model reply, covering Responses items and Chat/Anthropic content shapes.
pub fn reply_text(reply: &freehand_agent::turn::ModelReply) -> String {
    let mut out = String::new();
    for item in &reply.items {
        if let Some(array) = item.get("content").and_then(Value::as_array) {
            for part in array {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    out.push_str(text);
                }
            }
        } else if let Some(text) = item.get("content").and_then(Value::as_str) {
            out.push_str(text);
        } else if let Some(text) = item.get("text").and_then(Value::as_str) {
            out.push_str(text);
        }
    }
    out
}

/// Build the call-time session config: `eval.model` / `eval.route` over the routing pool or `config.json`
/// defaults, matching `freehand_agent::send_client::build_client_with_auth`.
pub fn resolve_model_cfg(
    eval_model: Option<&str>,
    eval_route: Option<&str>,
    freehand_home: &Path,
    now: f64,
) -> Result<Value, String> {
    let extras = freehand_routing::config::load(freehand_home).unwrap_or_default();
    let state = freehand_routing::config::load_state(freehand_home);
    let picked = freehand_routing::router::pick(&extras, &state, eval_route, now.max(0.0) as u64)?;
    let mut cfg = serde_json::Map::new();
    if let Some(route) = picked {
        for (key, value) in [
            ("provider", route.provider),
            ("api_base", route.api_base),
            ("api_key_env", route.api_key_env),
            ("model", route.model),
        ] {
            if !value.is_empty() {
                cfg.insert(key.to_string(), json!(value));
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string(freehand_home.join("config.json")) {
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            for key in ["provider", "api_base", "api_key_env", "model"] {
                if cfg.contains_key(key) {
                    continue;
                }
                if let Some(text) = value.get(key).and_then(Value::as_str).filter(|text| !text.is_empty()) {
                    cfg.insert(key.to_string(), json!(text));
                }
            }
        }
    }
    if let Some(model) = eval_model.filter(|model| !model.is_empty()) {
        cfg.insert("model".to_string(), json!(model));
    }
    if cfg.is_empty() {
        return Err("no model route or connection settings available for assessment".to_string());
    }
    Ok(Value::Object(cfg))
}

/// Read-only repo glimpse for assessment: the user AGENTS.md excerpt and work-root entry names only.
pub fn repo_context(state_dir: &Path, freehand_home: &Path, max_items: usize) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(text) = std::fs::read_to_string(freehand_home.join("AGENTS.md")) {
        let excerpt: String = text.lines().take(12).collect::<Vec<_>>().join(" | ");
        if !excerpt.trim().is_empty() {
            out.push(format!(
                "用户 AGENTS.md 摘要：{}",
                crate::model::truncate_utf8(&excerpt, 800)
            ));
        }
    }
    let root = state_dir.join("work");
    if let Ok(entries) = std::fs::read_dir(&root) {
        let names: Vec<String> = entries
            .flatten()
            .take(max_items.max(1))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        if !names.is_empty() {
            out.push(format!("已有工单目录：{}", names.join(", ")));
        }
    }
    out
}

/// The production assessor: routes through `freehand-rs`'s existing model client.
pub struct ModelAssessor {
    pub eval_model: Option<String>,
    pub eval_route: Option<String>,
    pub freehand_home: PathBuf,
}

impl ModelAssessor {
    pub fn from_config(cfg: &SuperAgentConfig, freehand_home: &Path) -> ModelAssessor {
        ModelAssessor {
            eval_model: cfg.eval.model.clone(),
            eval_route: cfg.eval.route.clone(),
            freehand_home: freehand_home.to_path_buf(),
        }
    }
}

impl Assessor for ModelAssessor {
    fn assess<'a>(
        &'a self,
        input: &'a AssessInput,
    ) -> Pin<Box<dyn Future<Output = Result<Assessment, String>> + Send + 'a>> {
        Box::pin(async move {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(0.0);
            let cfg = resolve_model_cfg(
                self.eval_model.as_deref(),
                self.eval_route.as_deref(),
                &self.freehand_home,
                now,
            )?;
            let auth = self.freehand_home.join("auth.json");
            let auth_path = auth.is_file().then_some(auth.as_path());
            let client = freehand_agent::send_client::build_client_with_auth(&cfg, "superagent-assess", auth_path)?;
            let prompt = build_prompt(input);
            let items = vec![freehand_agent::turn::user_message(&prompt)];
            let mut last_error = String::new();
            for attempt in 0..2 {
                match client.call(&items, &cfg).await {
                    Ok(reply) => {
                        let text = reply_text(&reply);
                        match parse_assessment(&text) {
                            Ok(assessment) => return Ok(assessment),
                            Err(error) => {
                                last_error = error;
                                if attempt == 0 {
                                    continue;
                                }
                            }
                        }
                    }
                    Err(failure) => {
                        last_error = format!("model call failed: {}", failure.message);
                        break;
                    }
                }
            }
            Err(last_error)
        })
    }
}

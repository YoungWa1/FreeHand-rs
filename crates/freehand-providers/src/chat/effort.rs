//! `_chat_effort` (`providers._chat_effort`): the reasoning/thinking fields one Chat target wants.

use serde_json::{json, Map, Value};

use crate::host::{any_suffix as ends_with_any, matches as domain};
use freehand_core::py::{py_str, truthy as py_truthy};

use super::starts_with_any;

/// The provider fields that carry an effort level, in the order `_chat_effort` inserts them
/// (`providers._chat_effort`).
///
/// This returns the *fragment to merge into the body*, not a sub-key of it.
pub fn effort(effort: Option<&Value>, host: &str, slug: &str) -> Map<String, Value> {
    let Some(effort) = effort.filter(|v| py_truthy(v)) else {
        return Map::new();
    };
    let eff = py_str(effort);
    let off = eff == "none" || eff == "off";
    let mut out = Map::new();

    if host.contains("openrouter.ai") {
        out.insert(
            "reasoning".into(),
            json!({"effort": if off { "none".to_string() } else { eff }}),
        );
        return out;
    }
    if domain(host, "deepseek.com") || starts_with_any(slug, &["deepseek-reasoner", "deepseek-v3.2", "deepseek-v4"]) {
        out.insert(
            "thinking".into(),
            json!({"type": if off { "disabled" } else { "enabled" }}),
        );
        if !off && starts_with_any(slug, &["deepseek-v4", "deepseek-flash"]) {
            out.insert("reasoning_effort".into(), Value::String(eff));
        }
        return out;
    }
    if ends_with_any(host, &["moonshot.ai", "moonshot.cn", "kimi.ai", "kimi.com"])
        || starts_with_any(slug, &["kimi-k2", "kimi-k3"])
    {
        if slug.starts_with("kimi-k3") {
            if !off {
                out.insert("reasoning_effort".into(), Value::String(eff));
            }
        } else if slug.starts_with("kimi-k2.7") {
            // kimi-k2.7 always thinks: `off` is ignored (`providers._TrackedNetStream.__init__`).
            out.insert("thinking".into(), json!({"type": "enabled"}));
        } else if starts_with_any(slug, &["kimi-k2.5", "kimi-k2.6"]) {
            out.insert(
                "thinking".into(),
                json!({"type": if off { "disabled" } else { "enabled" }}),
            );
        }
        return out;
    }
    if ends_with_any(host, &["bigmodel.cn", "z.ai"])
        || starts_with_any(slug, &["glm-4.5", "glm-4.6", "glm-4.7", "glm-5"])
    {
        // `re.match(r"glm-(?:5\.[3-9]|[6-9])", slug)` (`providers._StallWatch.error`): GLM-5.3 and later always think; a
        // disabled request is an error there, so `off` still reports `enabled` and drops the effort.
        if glm_thinks_regardless(slug) {
            out.insert("thinking".into(), json!({"type": "enabled"}));
            if !off {
                out.insert("reasoning_effort".into(), Value::String(eff));
            }
        } else if slug.starts_with("glm-5.2") && !off {
            // GLM-5.2 takes an effort only when one was actually asked for (`providers._TrackedNetStream.__getattr__`).
            out.insert("thinking".into(), json!({"type": "enabled"}));
            out.insert("reasoning_effort".into(), Value::String(eff));
        } else {
            out.insert(
                "thinking".into(),
                json!({"type": if off { "disabled" } else { "enabled" }}),
            );
        }
        return out;
    }
    if slug == "minimax-m4" && matches!(host, "api.minimax.io" | "api.minimax.cn" | "api.minimaxi.com") {
        // M4 always reasons adaptively; off/none are not valid effort values (`providers.get`). The host
        // match is exact equality, not a suffix: a gateway carrying the name does not get this rule.
        if matches!(eff.as_str(), "low" | "medium" | "high" | "xhigh" | "max") {
            out.insert("reasoning_effort".into(), Value::String(eff));
        }
        return out;
    }
    if ends_with_any(host, &["minimax.io", "minimax.cn", "minimaxi.com"])
        || starts_with_any(slug, &["minimax-m2", "minimax-m3"])
    {
        // M3.1-Flash always thinks and takes low..max; disabled/none is a 400, so `off` sends nothing
        // (`providers._hook_httpx_sockets`). M3 (before 3.1) switches adaptive thinking. M2.x always thinks.
        if slug.starts_with("minimax-m3.1") {
            if !off {
                out.insert("reasoning_effort".into(), Value::String(eff));
            }
        } else if slug.starts_with("minimax-m3") {
            out.insert(
                "thinking".into(),
                json!({"type": if off { "disabled" } else { "adaptive" }}),
            );
        }
        return out;
    }
    if ends_with_any(host, &["aliyuncs.com", "qwencloud.com"]) {
        out.insert("enable_thinking".into(), Value::Bool(!off));
        if !off && starts_with_any(slug, &["qwen3.8", "qwen4"]) {
            out.insert("reasoning_effort".into(), Value::String(eff));
        }
        return out;
    }
    if host.ends_with("mistral.ai")
        || starts_with_any(slug, &["mistral-large-4", "mistral-medium-26", "mistral-medium-3"])
    {
        if slug.starts_with("deepseek-v4") {
            // `providers._TrackedNetStream.__getattr__` (0.1.4): hosted DeepSeek takes Mistral's effort field, not DeepSeek's toggle.
            out.insert(
                "reasoning_effort".into(),
                Value::String(if off { "none".to_string() } else { eff }),
            );
        } else if slug.starts_with("mistral-large-4") {
            if !off {
                out.insert("reasoning_effort".into(), Value::String(eff));
            }
        } else if starts_with_any(slug, &["mistral-medium-26", "mistral-medium-3"]) {
            out.insert(
                "reasoning_effort".into(),
                Value::String(if off { "none".to_string() } else { eff }),
            );
        }
        return out;
    }
    if domain(host, "groq.com") && starts_with_any(slug, &["gpt-oss", "qwen3"]) {
        if !off {
            out.insert("reasoning_effort".into(), Value::String(eff));
        } else if slug.starts_with("qwen3") {
            out.insert("reasoning_effort".into(), Value::String("none".into()));
        }
        return out;
    }
    if domain(host, "generativelanguage.googleapis.com")
        || starts_with_any(
            slug,
            &[
                "gemini-2.5",
                "gemini-3",
                "gemini-4",
                "o1",
                "o3",
                "o4",
                "gpt-5",
                "gpt-6",
                "grok-3-mini",
                "grok-4",
                "qwen3",
                "qwen4",
            ],
        )
    {
        // Gemini's own endpoint maps "off" to its default instead of naming an effort (`providers._post`).
        if !(off && domain(host, "generativelanguage.googleapis.com")) {
            out.insert("reasoning_effort".into(), Value::String(eff));
        }
    }
    out
}

/// `re.match(r"glm-(?:5\.[3-9]|[6-9])", slug)` (`providers._StallWatch.start`), anchored at the start like `re.match`.
///
/// The pattern only consumes a prefix, so `glm-5.30` and `glm-6-something` match too.
fn glm_thinks_regardless(slug: &str) -> bool {
    let Some(rest) = slug.strip_prefix("glm-") else {
        return false;
    };
    if let Some(minor_or_later) = rest.strip_prefix("5.") {
        return minor_or_later.chars().next().is_some_and(|c| ('3'..='9').contains(&c));
    }
    rest.chars().next().is_some_and(|c| ('6'..='9').contains(&c))
}

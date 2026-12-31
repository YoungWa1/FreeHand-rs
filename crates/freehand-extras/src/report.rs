//! `--doctor`, `--routes`, `--report`: read-only views over the optional layer's files (no network, no telemetry).

use std::io::Write;
use std::path::Path;

use serde_json::Value;

use crate::gate;
use freehand_routing::config;
use freehand_routing::router;

fn auth_keys(home: &Path) -> (serde_json::Map<String, Value>, Option<String>) {
    let path = home.join("auth.json");
    match freehand_core::fsutil::read_text(&path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => {
                let keys = map
                    .get("api_keys")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                (keys, None)
            }
            Ok(_) => (
                Default::default(),
                Some(format!("{} is not a JSON object", path.display())),
            ),
            Err(error) => (
                Default::default(),
                Some(format!("{} is not valid JSON ({error})", path.display())),
            ),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Default::default(), None),
        Err(error) => (
            Default::default(),
            Some(format!("{} cannot be read ({error})", path.display())),
        ),
    }
}

/// Summarize the core's `config.json` (0.2.1 adds `request_user_input`, `auto_update`/`update_check` and
/// `custom_context`). The file is validated but never rewritten, and `custom_context` is never echoed because it
/// may contain private instructions.
fn config_settings(home: &Path) -> Result<String, String> {
    let path = home.join("config.json");
    let text = match freehand_core::fsutil::read_text(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok("config.json：未创建（使用核心默认值）".to_string());
        }
        Err(error) => return Err(format!("{} cannot be read ({error})", path.display())),
    };
    let value: Value =
        serde_json::from_str(&text).map_err(|error| format!("{} is not valid JSON ({error})", path.display()))?;
    let Some(map) = value.as_object() else {
        return Err(format!("{} is not a JSON object", path.display()));
    };
    let bool_text = |key: &str| {
        map.get(key).map(|value| match value.as_bool() {
            Some(flag) => format!("{key}={flag}"),
            None => format!("{key}=非布尔值"),
        })
    };
    let mut parts = Vec::new();
    for key in ["request_user_input", "auto_update", "update_check"] {
        if let Some(text) = bool_text(key) {
            parts.push(text);
        }
    }
    if let Some(value) = map.get("custom_context") {
        let state = match value.as_str() {
            Some(text) if !text.trim().is_empty() => "已设置",
            Some(_) => "空",
            None => "非字符串",
        };
        parts.push(format!("custom_context={state}"));
    }
    Ok(if parts.is_empty() {
        "config.json：可读".to_string()
    } else {
        format!("config.json：可读（{}）", parts.join("，"))
    })
}

fn key_available(env_name: &str, keys: &serde_json::Map<String, Value>) -> bool {
    if env_name.is_empty() {
        return true; // a local / keyless endpoint
    }
    if std::env::var(env_name).map(|value| !value.is_empty()).unwrap_or(false) {
        return true;
    }
    keys.get(env_name)
        .and_then(Value::as_str)
        .map(|key| !key.is_empty())
        .unwrap_or(false)
}

/// Print `--routes`.
pub fn list_routes(home: &Path, out: &mut dyn Write) {
    let extras = match config::load(home) {
        Ok(extras) => extras,
        Err(error) => {
            let _ = writeln!(out, "{error}");
            return;
        }
    };
    let state = config::load_state_ro(home);
    let now = now_secs();
    if extras.routes.is_empty() {
        let _ = writeln!(
            out,
            "no routes yet — run `freehand-rs --setup` or edit {}",
            config::config_path(home).display()
        );
        return;
    }
    for route in &extras.routes {
        let default = if extras.default_route.as_deref() == Some(route.name.as_str()) {
            "* "
        } else {
            "  "
        };
        let _ = writeln!(out, "{default}{}", router::describe(route, &state, now));
    }
}

/// Print `--doctor` and return whether every check passed.
pub fn doctor(home: &Path, out: &mut dyn Write) -> bool {
    let mut ok = true;
    let _ = writeln!(out, "FreeHand-rs 自检（不联网、不上报）");
    // The core CLI is linked into this executable (the unified runtime): there is no separate `freehand.exe` to
    // find, so the doctor reports the embedded core instead of probing PATH.
    let _ = writeln!(
        out,
        "  核心：内嵌 FreeHand {}（本构建 freehand-rs {}；统一运行时，无需外部 freehand）",
        freehand_core::PRODUCT_VERSION,
        freehand_core::APP_VERSION
    );
    match config_settings(home) {
        Ok(summary) => {
            let _ = writeln!(out, "  {summary}");
        }
        Err(error) => {
            let _ = writeln!(out, "  [x] {error}");
            ok = false;
        }
    }
    let extras = match config::load(home) {
        Ok(extras) => extras,
        Err(error) => {
            let _ = writeln!(out, "  [x] {error}");
            return false;
        }
    };
    let (keys, auth_problem) = auth_keys(home);
    if let Some(problem) = auth_problem {
        let _ = writeln!(out, "  [x] {problem}");
        ok = false;
    } else {
        let _ = writeln!(out, "  auth.json：可读（已存 {} 个密钥）", keys.len());
    }
    if extras.routes.is_empty() {
        let _ = writeln!(out, "  [x] 未配置路由：运行 `freehand-rs --setup`");
        ok = false;
    }
    let state = config::load_state_ro(home);
    let now = now_secs();
    for route in &extras.routes {
        let key_ok = key_available(&route.api_key_env, &keys);
        let mark = if key_ok { "ok" } else { "x" };
        let key_text = if route.api_key_env.is_empty() {
            "key: 不需要".to_string()
        } else if key_ok {
            format!("key: {} 已就绪", route.api_key_env)
        } else {
            format!("key: {} 缺失（环境变量或 auth.json 均无）", route.api_key_env)
        };
        let _ = writeln!(out, "  [{mark}] {}  | {key_text}", router::describe(route, &state, now));
        if !key_ok {
            ok = false;
        }
    }
    if extras.approval.enabled && !gate::mode_is_known(&extras.approval.mode) {
        let _ = writeln!(
            out,
            "  [x] 审批门模式 {} 无效（应为 deny、ask、yolo 或 off）",
            extras.approval.mode
        );
        ok = false;
    } else if gate::enforces(&extras.approval) {
        match gate::resolve_real_bash() {
            Some(real) => {
                let _ = writeln!(
                    out,
                    "  审批门：启用（模式 {}；真实 shell {}）",
                    extras.approval.mode,
                    real.display()
                );
            }
            None => {
                let _ = writeln!(out, "  [x] 审批门已启用但找不到真实 shell");
                ok = false;
            }
        }
    } else if extras.approval.enabled && extras.approval.mode == "yolo" {
        let _ = writeln!(out, "  审批门：已配置但被 yolo 模式绕过（不拒绝危险命令）");
    } else {
        let _ = writeln!(out, "  审批门：未启用（默认与上游行为一致）");
    }
    let _ = writeln!(
        out,
        "结论：{}",
        if ok {
            "全部就绪"
        } else {
            "有未就绪项（见 [x]）"
        }
    );
    ok
}

/// Print `--report`: aggregated per-route counters from `extras-state.json`.
pub fn report(home: &Path, out: &mut dyn Write) {
    let (extras, config_error) = match config::load(home) {
        Ok(extras) => (extras, None),
        Err(error) => (config::Extras::default(), Some(error)),
    };
    let state = config::load_state_ro(home);
    let now = now_secs();
    let _ = writeln!(out, "FreeHand-rs 运行统计（本地 extras-state.json，不上报）");
    if let Some(error) = &config_error {
        let _ = writeln!(out, "  [x] extras.json 无法读取：{error}");
    }
    if state.routes.is_empty() && extras.routes.is_empty() {
        let _ = writeln!(out, "  还没有路由调用记录。");
        sessions_summary(home, out);
        return;
    }
    let names: std::collections::BTreeSet<&String> = state
        .routes
        .keys()
        .chain(extras.routes.iter().map(|route| &route.name))
        .collect();
    for name in names {
        let entry = state.routes.get(name).cloned().unwrap_or_default();
        let total = entry.ok + entry.fail;
        let rate = if total == 0 {
            0.0
        } else {
            entry.ok as f64 / total as f64 * 100.0
        };
        let budget = extras
            .routes
            .iter()
            .find(|route| &route.name == name)
            .and_then(|route| route.daily_budget)
            .map(|b| format!(" / 日预算 {b}"))
            .unwrap_or_default();
        let cooling = if entry.cooldown_until > now {
            format!(" 冷却 {}s", entry.cooldown_until - now)
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "  {name}: 调用 {}（今日 {} 次{budget}），成功 {} / 失败 {}（{rate:.0}%）{cooling}",
            total,
            state.calls_today(name, now),
            entry.ok,
            entry.fail
        );
    }
    sessions_summary(home, out);
}

/// Aggregated session counters from `$FREEHAND_HOME/sessions/*/.state/meta.json` (read-only).
#[derive(Debug, Clone, Default)]
pub struct SessionStats {
    pub sessions: u64,
    pub with_meta: u64,
    pub model_calls: u64,
    pub tool_calls: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub statuses: std::collections::BTreeMap<String, u64>,
}

impl SessionStats {
    pub fn cache_hit_pct(&self) -> f64 {
        if self.input_tokens > 0 {
            self.cached_tokens as f64 / self.input_tokens as f64 * 100.0
        } else {
            0.0
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "sessions": self.sessions,
            "with_meta": self.with_meta,
            "model_calls": self.model_calls,
            "tool_calls": self.tool_calls,
            "input_tokens": self.input_tokens,
            "cached_tokens": self.cached_tokens,
            "cache_write_tokens": self.cache_write_tokens,
            "output_tokens": self.output_tokens,
            "cost_usd": self.cost_usd,
            "cache_hit_pct": self.cache_hit_pct(),
            "statuses": self.statuses,
        })
    }
}

/// Unreadable sessions are counted but skipped; a missing `sessions/` directory reads as all zeros.
pub fn sessions_stats(home: &Path) -> SessionStats {
    let mut stats = SessionStats::default();
    let Ok(entries) = std::fs::read_dir(home.join("sessions")) else {
        return stats;
    };
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        stats.sessions += 1;
        let meta_path = entry.path().join(".state").join("meta.json");
        let Ok(text) = freehand_core::fsutil::read_text(&meta_path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        stats.with_meta += 1;
        let number = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
        stats.model_calls += number("model_calls");
        stats.tool_calls += number("tool_calls");
        stats.input_tokens += number("input_tokens");
        stats.cached_tokens += number("cached_tokens");
        stats.cache_write_tokens += number("cache_write_tokens");
        stats.output_tokens += number("output_tokens");
        stats.cost_usd += value.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
        let status = value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        *stats.statuses.entry(status).or_insert(0) += 1;
    }
    stats
}

/// Print the session summary (shared with `--serve`).
pub fn sessions_summary(home: &Path, out: &mut dyn Write) {
    let stats = sessions_stats(home);
    if !home.join("sessions").is_dir() {
        let _ = writeln!(
            out,
            "会话统计：还没有 sessions 目录（{}）",
            home.join("sessions").display()
        );
        return;
    }
    if stats.sessions == 0 {
        let _ = writeln!(out, "会话统计：还没有会话。");
        return;
    }
    let status_text = stats
        .statuses
        .iter()
        .map(|(status, count)| format!("{status}={count}"))
        .collect::<Vec<_>>()
        .join(" ");
    let _ = writeln!(
        out,
        "会话统计（{} 个会话，{} 个有 meta）：模型调用 {} · 工具调用 {} · 输入 {} tokens（缓存命中 {:.0}%，写入 {}）· 输出 {} tokens · 成本 ${:.4}",
        stats.sessions,
        stats.with_meta,
        stats.model_calls,
        stats.tool_calls,
        stats.input_tokens,
        stats.cache_hit_pct(),
        stats.cache_write_tokens,
        stats.output_tokens,
        stats.cost_usd
    );
    let _ = writeln!(out, "  状态：{status_text}");
}

/// `--serve` payload: routes, counters and session totals as JSON. Never reads auth.json or key values.
pub fn status_json(home: &Path) -> Value {
    let (extras, config_error) = match config::load(home) {
        Ok(extras) => (extras, None),
        Err(error) => (config::Extras::default(), Some(error)),
    };
    let state = config::load_state_ro(home);
    let now = now_secs();
    let names: std::collections::BTreeSet<&String> = state
        .routes
        .keys()
        .chain(extras.routes.iter().map(|route| &route.name))
        .collect();
    let routes: Vec<Value> = names
        .iter()
        .map(|name| {
            let configured = extras.routes.iter().find(|route| &&route.name == name);
            let entry = state.routes.get(*name).cloned().unwrap_or_default();
            serde_json::json!({
                "name": name,
                "configured": configured.is_some(),
                "provider": configured.map(|route| route.provider.as_str()).unwrap_or(""),
                "model": configured.map(|route| route.model.as_str()).unwrap_or(""),
                "api_base": configured.map(|route| route.api_base.as_str()).unwrap_or(""),
                "api_key_env": configured.map(|route| route.api_key_env.as_str()).unwrap_or(""),
                "daily_budget": configured.and_then(|route| route.daily_budget),
                "calls_today": state.calls_today(name, now),
                "ok": entry.ok,
                "fail": entry.fail,
                "consecutive_failures": entry.consecutive_failures,
                "cooldown_s": entry.cooldown_until.saturating_sub(now),
                "last_error": entry.last_error,
            })
        })
        .collect();
    serde_json::json!({
        // The product version (APP_VERSION), the same one `--version` and the desktop shell print. The workspace
        // package version is only the upstream compatibility track (0.1.6) and reads as stale here (Y-F3).
        "version": freehand_core::APP_VERSION,
        "home": home.display().to_string(),
        "time_unix": now,
        "default_route": extras.default_route,
        "approval": {
            "enabled": extras.approval.enabled,
            "mode": extras.approval.mode,
            "extra_patterns": extras.approval.extra_patterns,
        },
        "subtasks": {
            "enabled": std::env::var("FREEHAND_SUBTASKS").map(|value| value == "1" || value == "true").unwrap_or(false),
            "max_depth": std::env::var("FREEHAND_SUBTASK_MAX_DEPTH").ok().and_then(|value| value.parse::<u32>().ok()).unwrap_or(2),
        },
        "routes": routes,
        "sessions": sessions_stats(home).to_json(),
        "config_error": config_error,
    })
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Tests run against a private `$FREEHAND_HOME`, never the machine's.
#[cfg(test)]
mod tests;

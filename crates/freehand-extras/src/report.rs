//! `--doctor`, `--routes`, `--report`: read-only views over the optional layer's files (no network, no telemetry).

use std::io::Write;
use std::path::Path;

use serde_json::Value;

use crate::gate;
use freehand_routing::config;
use freehand_routing::router;

fn auth_keys(home: &Path) -> (serde_json::Map<String, Value>, Option<String>) {
    let path = home.join("auth.json");
    match std::fs::read_to_string(&path) {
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
    let state = config::load_state(home);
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
pub fn doctor(home: &Path, freehand: &Path, out: &mut dyn Write) -> bool {
    let mut ok = true;
    let _ = writeln!(out, "FreeHand-rs 可选层自检（不联网、不上报）");
    if freehand.is_file() || std::env::var_os("PATH").is_some() {
        let _ = writeln!(out, "  核心程序 freehand：{}", freehand.display());
    } else {
        let _ = writeln!(out, "  [x] 找不到核心程序 freehand（设 FREEHAND_BIN 或放到同目录）");
        ok = false;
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
    let state = config::load_state(home);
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
    if extras.approval.enabled && extras.approval.mode != "off" {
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
                let _ = writeln!(out, "  [x] 审批门已启用但找不到真实 shell（FREEHAND_REAL_BASH）");
                ok = false;
            }
        }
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
    let extras = config::load(home).unwrap_or_default();
    let state = config::load_state(home);
    let now = now_secs();
    let _ = writeln!(out, "FreeHand-rs 运行统计（本地 extras-state.json，不上报）");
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

/// Aggregate session statistics from `$FREEHAND_HOME/sessions/*/.state/meta.json` (read-only, no telemetry).
///
/// Shows how many sessions exist, how many carry a meta file, total model/tool calls, tokens and cache hits, cost and
/// the status distribution. Unreadable sessions are counted but skipped; a missing `sessions/` directory is reported.
pub fn sessions_summary(home: &Path, out: &mut dyn Write) {
    let root = home.join("sessions");
    let Ok(entries) = std::fs::read_dir(&root) else {
        let _ = writeln!(out, "会话统计：还没有 sessions 目录（{}）", root.display());
        return;
    };
    let mut sessions = 0u64;
    let mut with_meta = 0u64;
    let mut model_calls = 0u64;
    let mut tool_calls = 0u64;
    let mut input_tokens = 0u64;
    let mut cached_tokens = 0u64;
    let mut cache_write_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cost_usd = 0.0f64;
    let mut statuses: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        sessions += 1;
        let meta_path = entry.path().join(".state").join("meta.json");
        let Ok(text) = std::fs::read_to_string(&meta_path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        with_meta += 1;
        let number = |key: &str| value.get(key).and_then(serde_json::Value::as_u64).unwrap_or(0);
        model_calls += number("model_calls");
        tool_calls += number("tool_calls");
        input_tokens += number("input_tokens");
        cached_tokens += number("cached_tokens");
        cache_write_tokens += number("cache_write_tokens");
        output_tokens += number("output_tokens");
        cost_usd += value.get("cost_usd").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
        let status = value
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        *statuses.entry(status).or_insert(0) += 1;
    }
    if sessions == 0 {
        let _ = writeln!(out, "会话统计：还没有会话。");
        return;
    }
    let cache_hit = if input_tokens > 0 {
        cached_tokens as f64 / input_tokens as f64 * 100.0
    } else {
        0.0
    };
    let status_text = statuses
        .iter()
        .map(|(status, count)| format!("{status}={count}"))
        .collect::<Vec<_>>()
        .join(" ");
    let _ = writeln!(
        out,
        "会话统计（{sessions} 个会话，{with_meta} 个有 meta）：模型调用 {model_calls} · 工具调用 {tool_calls} · 输入 {input_tokens} tokens（缓存命中 {cache_hit:.0}%，写入 {cache_write_tokens}）· 输出 {output_tokens} tokens · 成本 ${cost_usd:.4}"
    );
    let _ = writeln!(out, "  状态：{status_text}");
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Tests run against a private `$FREEHAND_HOME`, never the machine's.
#[cfg(test)]
mod tests {
    use super::*;
    use freehand_routing::config::{Approval, Extras, Route, RouterState};

    fn home(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-extras-report-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn route(name: &str, env: &str) -> Route {
        Route {
            name: name.into(),
            provider: "openai-chat".into(),
            api_base: "http://127.0.0.1:9/v1".into(),
            api_key_env: env.into(),
            model: "m".into(),
            priority: 1,
            daily_budget: Some(5),
            cooldown_s: 0,
        }
    }

    #[test]
    fn doctor_passes_when_keys_are_saved_and_fails_when_they_are_missing() {
        let home = home("doctor");
        let exe = home.join("freehand.exe");
        std::fs::write(&exe, b"stub").unwrap();
        let extras = Extras {
            setup_version: 1,
            default_route: Some("gw".into()),
            routes: vec![route("gw", "FH_EXTRAS_TEST_MISSING_KEY")],
            approval: Approval::default(),
        };
        config::save(&home, &extras).unwrap();
        let mut out = Vec::new();
        assert!(!doctor(&home, &exe, &mut out), "a missing key is reported");
        assert!(String::from_utf8(out).unwrap().contains("缺失"));
        std::fs::write(
            home.join("auth.json"),
            r#"{"active":null,"accounts":{},"api_keys":{"FH_EXTRAS_TEST_MISSING_KEY":"k"}}"#,
        )
        .unwrap();
        let mut out = Vec::new();
        assert!(doctor(&home, &exe, &mut out));
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("全部就绪") && text.contains("已就绪"), "{text}");
    }

    #[test]
    fn doctor_reports_a_broken_auth_json_without_panicking() {
        let home = home("broken-auth");
        let exe = home.join("freehand.exe");
        std::fs::write(&exe, b"stub").unwrap();
        std::fs::write(home.join("auth.json"), "{not json").unwrap();
        config::save(&home, &Extras::default()).unwrap();
        let mut out = Vec::new();
        assert!(!doctor(&home, &exe, &mut out));
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("not valid JSON"), "{text}");
    }

    #[test]
    fn report_aggregates_counters_and_budget() {
        let home = home("report");
        let r = route("gw", "");
        config::save(
            &home,
            &Extras {
                routes: vec![r.clone()],
                ..Extras::default()
            },
        )
        .unwrap();
        let mut state = RouterState::default();
        state.record(&r, true, 1000);
        state.record(&r, true, 1000);
        state.record(&r, false, 1000);
        config::save_state(&home, &state);
        let mut out = Vec::new();
        report(&home, &mut out);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("成功 2 / 失败 1（67%）"), "{text}");
        assert!(text.contains("日预算 5"), "{text}");
    }

    #[test]
    fn route_list_marks_the_default_and_mentions_setup_when_empty() {
        let home = home("routes");
        let mut out = Vec::new();
        list_routes(&home, &mut out);
        assert!(String::from_utf8(out).unwrap().contains("--setup"));
        config::save(
            &home,
            &Extras {
                default_route: Some("gw".into()),
                routes: vec![route("gw", "UNSET_KEY")],
                ..Extras::default()
            },
        )
        .unwrap();
        let mut out = Vec::new();
        list_routes(&home, &mut out);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("* gw"), "{text}");
        assert_eq!(config::load(&home).unwrap().routes.len(), 1);
    }

    #[test]
    fn sessions_summary_aggregates_meta_and_reports_missing_meta() {
        let home = home("sessions");
        let a = home.join("sessions").join("a").join(".state");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(
            a.join("meta.json"),
            r#"{"status":"done","model_calls":3,"tool_calls":2,"input_tokens":1000,"cached_tokens":400,"cache_write_tokens":50,"output_tokens":200,"cost_usd":0.125}"#,
        )
        .unwrap();
        let b = home.join("sessions").join("b").join(".state");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(
            b.join("meta.json"),
            r#"{"status":"error","model_calls":1,"input_tokens":500,"cached_tokens":100,"cost_usd":0.025}"#,
        )
        .unwrap();
        std::fs::create_dir_all(home.join("sessions").join("c")).unwrap();
        let mut out = Vec::new();
        sessions_summary(&home, &mut out);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("3 个会话，2 个有 meta"), "{text}");
        assert!(text.contains("模型调用 4"), "{text}");
        assert!(text.contains("工具调用 2"), "{text}");
        assert!(text.contains("输入 1500 tokens（缓存命中 33%，写入 50）"), "{text}");
        assert!(text.contains("输出 200 tokens · 成本 $0.1500"), "{text}");
        assert!(text.contains("done=1 error=1"), "{text}");
    }

    #[test]
    fn sessions_summary_handles_an_empty_or_missing_home() {
        let home = home("nosessions");
        let mut out = Vec::new();
        sessions_summary(&home, &mut out);
        assert!(String::from_utf8(out).unwrap().contains("还没有 sessions 目录"));
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        let mut out = Vec::new();
        sessions_summary(&home, &mut out);
        assert!(String::from_utf8(out).unwrap().contains("还没有会话"));
    }
}

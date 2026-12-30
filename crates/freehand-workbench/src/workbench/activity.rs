//! G6 usage, G7 tasks (`workbench.Workbench.get`, 0.2.2): Activity lists only interactive conversations and reads
//! each card's model, outcome and summary through a stamp cache, while Usage keeps every listed session.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use freehand_session::stamp::{file_stamp, FileStamp};

use super::*;

/// The two file stamps a cached Activity card was read from: `config.json` and `.state/workbench.json`.
type ActivityStamp = (Option<FileStamp>, Option<FileStamp>);

/// What an Activity card needs from a session folder, cached by its stamp. Never the whole config.
type ActivityCache = HashMap<(PathBuf, PathBuf), (ActivityStamp, Map<String, Value>)>;

fn activity_cache() -> &'static Mutex<ActivityCache> {
    static CACHE: OnceLock<Mutex<ActivityCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `Workbench._activity_details`: other windows can replace either file, so cache only the fields a card uses.
fn activity_details(home: &Path, path: &Path) -> (ActivityStamp, Map<String, Value>) {
    let config_path = path.join("config.json");
    let ended_path = path.join(".state").join("workbench.json");
    let stamp: ActivityStamp = (file_stamp(&config_path), file_stamp(&ended_path));
    let key = (home.to_path_buf(), path.to_path_buf());
    if let Ok(cache) = activity_cache().lock() {
        if let Some((cached_stamp, details)) = cache.get(&key) {
            if *cached_stamp == stamp {
                return (stamp, details.clone());
            }
        }
    }
    let result = read_json(&ended_path);
    let config = read_json(&config_path);
    let mut details = Map::new();
    details.insert(
        "model".to_string(),
        config
            .get("model")
            .cloned()
            .unwrap_or_else(|| Value::String(String::new())),
    );
    details.insert(
        "outcome".to_string(),
        result.get("outcome").cloned().unwrap_or(Value::Null),
    );
    details.insert(
        "summary".to_string(),
        result.get("summary").cloned().unwrap_or(Value::Null),
    );
    let entry = (stamp, details);
    if let Ok(mut cache) = activity_cache().lock() {
        cache.insert(key, entry.clone());
    }
    entry
}

/// `self._activity = activity`: drop deleted conversations of this home after each complete scan.
fn publish_activity(home: &Path, activity: HashMap<PathBuf, (ActivityStamp, Map<String, Value>)>) {
    if let Ok(mut cache) = activity_cache().lock() {
        cache.retain(|(owner, _), _| owner != home);
        for (path, entry) in activity {
            cache.insert((home.to_path_buf(), path), entry);
        }
    }
}

/// `ui.urlparse_host`: the `netloc` of an API address, or the source's fallback phrase.
fn urlparse_host(api_base: &str) -> String {
    // `urllib.parse.urlparse(...)`: the authority starts after `//` (with or without a scheme) and ends at `/`, `?`
    // or `#`; `netloc` keeps userinfo and port, so this does not strip `user@`.
    let rest = match api_base.find("://") {
        Some(index) => &api_base[index + 3..],
        None => api_base.strip_prefix("//").unwrap_or(""),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        "the server".to_string()
    } else {
        authority.to_string()
    }
}

/// The provider's own `api_base` (`providers.py`: `Responses`, `Anthropic`, `Chat`, `Copilot`), or `""` for a
/// provider this build does not know (the source catches the `ValueError` and falls back to `""` too).
fn provider_api_base(name: &str) -> &'static str {
    match name {
        "openai-responses" => "https://api.openai.com/v1",
        "anthropic" => "https://api.anthropic.com",
        "openai-chat" => "",
        "copilot" => "https://api.githubcopilot.com",
        _ => "",
    }
}

/// `ui.service_text`: the service a session's requests go to, in a few words for the sidebar.
/// *kind* is the credential its last call was signed with, when it has made one.
///
/// The `"ChatGPT plan"` / `"GitHub Copilot"` results are the hidden dependency of the page's plan-limit ring: it pairs
/// the `/api/workbench/limits` row's `service` with them (`web/app.js:2629`), so this must not drift.
fn service_text(home: &Path, config: &Map<String, Value>, kind: &str) -> String {
    let provider = config
        .get("provider")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or("openai-responses");
    let base = config
        .get("api_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let own = provider_api_base(provider).trim_end_matches('/').to_string();
    if provider == "copilot" {
        return "GitHub Copilot".to_string();
    }
    if !base.is_empty() && !own.is_empty() && base != own {
        // A server of the person's own is one service whichever API it is spoken to in.
        return urlparse_host(&base);
    }
    if provider == "anthropic" {
        return "Anthropic API".to_string();
    }
    if provider == "openai-chat" {
        for service in freehand_session::presets::SERVICES.iter() {
            let spec_base = service.api_base.unwrap_or("").trim_end_matches('/');
            if service.provider == provider && spec_base == base {
                return format!("{} API", service.label);
            }
        }
        return if base.is_empty() {
            "No service set".to_string()
        } else {
            urlparse_host(&base)
        };
    }
    if kind == "chatgpt" || (kind.is_empty() && super::get::plan_signs(home, config)) {
        return "ChatGPT plan".to_string();
    }
    "OpenAI API".to_string()
}

/// `s.get("meta") or s.get("progress") or {}` (0.2.2): a session without `meta` (a sidebar summary) still carries
/// `progress`, the three counters Activity needs.
fn session_meta(session: &Value) -> Map<String, Value> {
    let pick = |key: &str| {
        session
            .get(key)
            .filter(|value| py_truthy(Some(value)))
            .and_then(Value::as_object)
            .cloned()
    };
    pick("meta").or_else(|| pick("progress")).unwrap_or_default()
}

/// `GET usage` / `GET tasks` (`workbench.Workbench.get`).
pub fn run<H: GetHost + ?Sized>(host: &H, action: &str) -> Result<Value, ActionError> {
    let tasks = action == "tasks";
    let home = host.home();
    let seen_text = ui_state_read(&home)?
        .get("freehand.seen")
        .cloned()
        .unwrap_or_else(|| "{}".to_string());
    let seen: Map<String, Value> = serde_json::from_str::<Value>(&seen_text)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .ok_or_else(|| ActionError::unexpected("freehand.seen is not a JSON object"))?;
    let controllers = host.controllers();
    let sessions = if tasks {
        host.listed_task_sessions()
    } else {
        host.listed_sessions()
    };
    let mut rows = Vec::new();
    let mut activity: HashMap<PathBuf, (ActivityStamp, Map<String, Value>)> = HashMap::new();
    for session in sessions {
        let id = session
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let path = session
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let dir = Path::new(&path);
        let meta = session_meta(&session);
        let mut row = match host.row(&session) {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        let busy = py_truthy(row.get("busy")) || locked_session(dir);
        row.insert("busy".into(), Value::Bool(busy));
        let ended = if tasks {
            let entry = activity_details(&home, dir);
            activity.insert(dir.to_path_buf(), entry.clone());
            row.insert("model".into(), entry.1.get("model").cloned().unwrap_or(Value::Null));
            entry.1
        } else {
            read_json(&dir.join(".state").join("workbench.json"))
        };
        let outcome = ended.get("outcome").cloned();
        let mut current = match &outcome {
            Some(value) if py_truthy(Some(value)) => value.clone(),
            _ => meta
                .get("status")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
        };
        if !busy && meta.get("status").and_then(Value::as_str) == Some("running") {
            current = Value::String("interrupted".to_string());
        }
        if !tasks {
            let config = read_json(&dir.join("config.json"));
            let model = config
                .get("model")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new()));
            // `ui.service_text(config, str(meta.get("auth") or ""))`: the plan ring pairs this name with the limits
            // row.
            let kind = meta.get("auth").map(crate::export::py_str_value).unwrap_or_default();
            let service = service_text(&home, &config, &kind);
            let plan = PLAN_SERVICES.iter().any(|name| *name == service);
            row.insert("cost".into(), meta.get("cost_usd").cloned().unwrap_or_else(|| json!(0)));
            row.insert(
                "cost_known".into(),
                meta.get("cost_known").cloned().unwrap_or(Value::Bool(true)),
            );
            row.insert("model".into(), model);
            // A plan is not billed by the token: its cost is what the same use would cost by key
            // (`workbench.Workbench.get`).
            row.insert("service".into(), Value::String(service));
            row.insert("plan".into(), Value::Bool(plan));
            row.insert(
                "input".into(),
                meta.get("input_tokens").cloned().unwrap_or_else(|| json!(0)),
            );
            row.insert(
                "output".into(),
                meta.get("output_tokens").cloned().unwrap_or_else(|| json!(0)),
            );
        }
        let summary = if outcome.as_ref() == Some(&current) {
            ended.get("summary").cloned().unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let summary = match summary {
            Value::String(text) => Value::String(text),
            Value::Null => Value::String(String::new()),
            other => Value::String(crate::export::py_str_value(&other)),
        };
        row.insert("updated".into(), session.get("updated").cloned().unwrap_or(Value::Null));
        row.insert("status".into(), current);
        row.insert("seen".into(), seen.get(&id).cloned().unwrap_or_else(|| json!(0)));
        row.insert("summary".into(), summary);
        let controller = controllers.iter().find(|ctx| ctx.id == id);
        if busy {
            let live = controller
                .and_then(|ctx| ctx.live.as_ref())
                .and_then(|live| live.meta.clone())
                .unwrap_or(Value::Object(meta.clone()));
            let since = controller
                .and_then(|ctx| ctx.live.as_ref())
                .and_then(|live| live.asked_at.or(live.elsewhere_since))
                .filter(|value| *value != 0.0)
                .map(|value| json!(value))
                .or_else(|| session.get("asked").cloned().filter(|value| py_truthy(Some(value))))
                .unwrap_or_else(|| session.get("updated").cloned().unwrap_or(Value::Null));
            let doing = controller
                .and_then(|ctx| ctx.live.as_ref())
                .filter(|live| live.busy)
                .and_then(|live| live.doing.clone());
            row.insert("since".into(), since);
            row.insert("doing".into(), doing.unwrap_or(Value::Null));
            row.insert(
                "steps".into(),
                live.get("model_calls").cloned().unwrap_or_else(|| json!(0)),
            );
            row.insert(
                "commands".into(),
                live.get("bash_calls").cloned().unwrap_or_else(|| json!(0)),
            );
        }
        rows.push(Value::Object(row));
    }
    if tasks {
        publish_activity(&home, activity);
        return Ok(json!({"items": rows}));
    }
    Ok(json!({
        "items": rows,
        "note": "Local session estimates, not a provider bill or remaining subscription quota.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_details_reuses_a_matching_stamp_and_notices_a_rewrite() {
        let root = std::env::temp_dir().join(format!("fh-activity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".state")).unwrap();
        std::fs::write(root.join("config.json"), r#"{"model":"first"}"#).unwrap();
        std::fs::write(root.join(".state/workbench.json"), r#"{"outcome":"replied"}"#).unwrap();
        let home = root.parent().unwrap().to_path_buf();
        let (stamp, first) = activity_details(&home, &root);
        assert_eq!(first["model"], "first");
        assert_eq!(first["outcome"], "replied");
        // A cached entry with the same stamp is served without reading the files again.
        if let Ok(mut cache) = activity_cache().lock() {
            let mut planted = first.clone();
            planted.insert("model".into(), Value::String("cached".into()));
            cache.insert((home.clone(), root.clone()), (stamp, planted));
        }
        let (_, reused) = activity_details(&home, &root);
        assert_eq!(reused["model"], "cached");
        // Rewriting either file changes its stamp and is read again.
        std::fs::write(root.join("config.json"), r#"{"model":"second-longer"}"#).unwrap();
        let (_, changed) = activity_details(&home, &root);
        assert_eq!(changed["model"], "second-longer");
        let _ = std::fs::remove_dir_all(&root);
    }
}

//! The one tool the model gets (`bash`) and the validation of a streamed tool call's arguments.
//!
//! The descriptions are model-visible input: they are copied byte for byte from `agent.py`, including the two spaces
//! after `2>&1 &`, U+2013 (en dash) in "5–10" and U+2192 (arrow) in "ls → …". Do not reflow them.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::tokens::py_json_dumps_ascii;

/// The result text a tool call gets when the agent process stopped before it returned.
pub const NO_RESULT: &str = "[harness] this tool call has no result: the agent process stopped before it returned";

/// The APIs' answers to a tool call without a result (Messages, Responses, Chat Completions), case-insensitive.
pub const UNPAIRED: &str =
    "`tool_use` ids were found without `tool_result` blocks|No tool output found for function call|\
must be followed by tool messages responding to each|number of function response parts|\
not the same number of function calls and responses";

/// `bash`'s description, with `{user}` standing for the account commands run as (`root` in most task containers).
///
/// The original is an f-string plus two adjacent literals; this is the concatenation, unchanged.
pub const BASH_DESCRIPTION: &str = "Run a bash command (bash -lc) as {user} in the workdir from config.json. \
Returns combined stdout+stderr and the exit code; the process group is killed after timeout_s seconds (default from \
config.json). For a job that should keep running, start it detached and log to a file: nohup CMD > LOG 2>&1 &  then \
read LOG later.";

/// `bash`'s `description` argument: required, and elaborate about what a good description says.
pub const DESCRIPTION_PARAM: &str = "Required: a clear, concise description of what this command does, in active \
voice and in the person's language. Never use words like 'complex' or 'risk'; just describe what it does. Use plain \
words, not internal reasoning. Do not echo the command's text, flags or file paths: the person often reads this \
description without seeing the command. For simple commands (git, npm, standard CLI tools), keep it brief (about 5–10 \
English words, or similarly concise in the person's language): ls → 'List files in current directory'; git status → \
'Show working tree status'; npm install → 'Install package dependencies'. For commands harder to parse at a glance \
(pipes, obscure flags, etc.), add enough context to clarify what they do: find . -name '*.tmp' -delete → 'Find and \
delete temporary files recursively'; git reset --hard origin/main → 'Discard all local changes and match remote main'; \
curl -s url | jq '.data[]' → 'Fetch JSON from URL and extract data array elements'.";

/// The tool call's required string arguments, by tool name.
pub fn required_args(name: &str) -> &'static [&'static str] {
    match name {
        "bash" => &["command"],
        _ => &[],
    }
}

/// The regex the runtime uses to recognise an API's "tool call without a result" error.
pub fn unpaired_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(&format!("(?i){UNPAIRED}")).expect("UNPAIRED is a valid regex"))
}

/// `getpass.getuser()`: `LOGNAME`, `USER`, `LNAME`, `USERNAME`, else `"the current user"`.
///
/// The name goes into the bash tool's description ("Run a bash command (bash -lc) as {user} …"), which the model
/// sees, so it must be the account the command really runs as — not a fixed label. Upstream falls back to the same
/// sentence when every lookup fails (`agent.Agent.account`).
pub fn current_user() -> String {
    for key in ["LOGNAME", "USER", "LNAME", "USERNAME"] {
        if let Some(value) = std::env::var_os(key) {
            let text = value.to_string_lossy();
            if !text.is_empty() {
                return text.into_owned();
            }
        }
    }
    "the current user".to_string()
}

/// `agent.DEFAULT_CONFIG` — the one tool, bash, with the description argument appended in place.
///
/// Each call rebuilds the spec: `_tool_specs` hands out a fresh structure, because appending to a shared one would
/// grow `required` without bound.
pub fn tool_specs(user: &str) -> Vec<Value> {
    tool_specs_with(user, true)
}

/// `agent.tool_specs(user, interactive=...)`: a headless or Harbor run omits the bash `description` argument
/// (upstream 0.1.6 #795); interactive sessions keep it.
pub fn tool_specs_with(user: &str, interactive: bool) -> Vec<Value> {
    let mut specs = _tool_specs(user);
    if !interactive {
        return specs;
    }
    let params = specs[0]["parameters"].as_object_mut().expect("parameters is an object");

    if let Some(properties) = params.get_mut("properties").and_then(Value::as_object_mut) {
        properties.insert(
            "description".to_string(),
            serde_json::json!({"type": "string", "description": DESCRIPTION_PARAM}),
        );
    }
    if let Some(required) = params.get_mut("required").and_then(Value::as_array_mut) {
        required.push(Value::String("description".to_string()));
    }
    specs
}

/// `agent.tool_specs` — the spec before `tool_specs` appends its description argument.
pub fn _tool_specs(user: &str) -> Vec<Value> {
    let description = BASH_DESCRIPTION.replacen("{user}", user, 1);
    let mut parameters = Map::new();
    parameters.insert("type".to_string(), Value::String("object".to_string()));

    let mut properties = Map::new();
    let mut command = Map::new();
    command.insert("type".to_string(), Value::String("string".to_string()));
    properties.insert("command".to_string(), Value::Object(command));
    let mut timeout = Map::new();
    timeout.insert("type".to_string(), Value::String("integer".to_string()));
    timeout.insert(
        "description".to_string(),
        Value::String("seconds before the command is killed".to_string()),
    );
    properties.insert("timeout_s".to_string(), Value::Object(timeout));
    parameters.insert("properties".to_string(), Value::Object(properties));
    parameters.insert(
        "required".to_string(),
        Value::Array(vec![Value::String("command".to_string())]),
    );
    parameters.insert("additionalProperties".to_string(), Value::Bool(false));

    let mut spec = Map::new();
    spec.insert("type".to_string(), Value::String("function".to_string()));
    spec.insert("name".to_string(), Value::String("bash".to_string()));
    spec.insert("description".to_string(), Value::String(description));
    spec.insert("parameters".to_string(), Value::Object(parameters));
    vec![Value::Object(spec)]
}

/// Why a tool call cannot run as given, or `None`. Streamed tool inputs can arrive truncated or mistyped.
///
/// The required check is a *type* check (`isinstance(args.get(k), str)`), and `timeout_s` counts as valid when it is a
/// number, a bool (Python's `bool` is an `int` subclass) or a string whose stripped form is all digits.
pub fn invalid_arguments(name: &str, args: &Value) -> Option<String> {
    let Some(object) = args.as_object() else {
        return Some(format!("{name}: arguments must be a JSON object; nothing was run"));
    };

    let missing: Vec<&str> = required_args(name)
        .iter()
        .copied()
        .filter(|key| !object.get(*key).is_some_and(Value::is_string))
        .collect();
    if !missing.is_empty() {
        let received: String = py_json_dumps_ascii(args).chars().take(500).collect();
        return Some(format!(
            "{name}: missing or invalid argument(s) {}; nothing was run. Received: {received}",
            missing.join(", ")
        ));
    }

    let timeout = if name == "bash" { object.get("timeout_s") } else { None };
    if let Some(timeout) = timeout {
        if !timeout.is_null() && !timeout_is_seconds(timeout) {
            return Some("bash: timeout_s must be a number of seconds; nothing was run".to_string());
        }
    }
    None
}

fn timeout_is_seconds(value: &Value) -> bool {
    match value {
        // `bool` is an `int` subclass in Python, so `true`/`false` pass `isinstance(t, int)`.
        Value::Bool(_) | Value::Number(_) => true,
        // `str.isdigit()` is true for Unicode decimal digits (e.g. "٣") and false for "" or "1e3".
        Value::String(s) => {
            let s = s.trim();
            // Python's `str.isdigit()`: decimal digits plus superscripts ¹²³, but not fraction characters like ½ (X A15).
            !s.is_empty()
                && s.chars().all(|c| {
                    c.is_ascii_digit()
                        || matches!(c, '²' | '³' | '¹')
                        || (c.is_numeric()
                            && !matches!(
                                c,
                                '½' | '¼'
                                    | '¾'
                                    | '⅓'
                                    | '⅔'
                                    | '⅕'
                                    | '⅖'
                                    | '⅗'
                                    | '⅘'
                                    | '⅙'
                                    | '⅚'
                                    | '⅛'
                                    | '⅜'
                                    | '⅝'
                                    | '⅞'
                            ))
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn specs_have_the_original_key_order_and_required_list() {
        let specs = tool_specs("root");
        let text = serde_json::to_string(&specs).unwrap();
        assert!(text.starts_with(r#"[{"type":"function","name":"bash","description":"#));
        assert!(text.contains(r#""parameters":{"type":"object","properties":{"command":{"type":"string"}"#));
        assert!(text.contains(r#""required":["command","description"]"#));
        assert!(text.contains(&"as root ".to_string()));
        assert!(text.contains("2>&1 &  then read LOG later."));
        assert!(text.contains("5–10"));
        assert!(text.contains("ls → 'List files in current directory'"));
        assert_eq!(specs[0]["parameters"]["required"], json!(["command", "description"]));
    }

    #[test]
    fn repeated_calls_do_not_grow_the_required_list() {
        for _ in 0..3 {
            let specs = tool_specs("alice");
            assert_eq!(specs[0]["parameters"]["required"].as_array().unwrap().len(), 2);
        }
    }

    #[test]
    fn validation_matches_the_python_cases() {
        assert_eq!(invalid_arguments("bash", &json!({"command": "ls"})), None);
        assert_eq!(
            invalid_arguments("bash", &json!({"command": 123})).unwrap(),
            r#"bash: missing or invalid argument(s) command; nothing was run. Received: {"command": 123}"#
        );
        assert_eq!(
            invalid_arguments("bash", &json!({})).unwrap(),
            r#"bash: missing or invalid argument(s) command; nothing was run. Received: {}"#
        );
        assert_eq!(
            invalid_arguments("bash", &json!({"command": "ls", "timeout_s": "abc"})).unwrap(),
            "bash: timeout_s must be a number of seconds; nothing was run"
        );
        assert_eq!(
            invalid_arguments("bash", &json!({"command": "ls", "timeout_s": " 12 "})),
            None
        );
        assert_eq!(
            invalid_arguments("bash", &json!({"command": "ls", "timeout_s": 12.5})),
            None
        );
        assert_eq!(
            invalid_arguments("bash", &json!({"command": "ls", "timeout_s": true})),
            None
        );
        assert_eq!(
            invalid_arguments("bash", &json!({"command": "ls", "timeout_s": null})),
            None
        );
        assert_eq!(
            invalid_arguments("bash", &json!(["ls"])).unwrap(),
            "bash: arguments must be a JSON object; nothing was run"
        );
        assert_eq!(invalid_arguments("nope", &json!({"command": "ls"})), None);
        assert_eq!(
            invalid_arguments("bash", &json!({"command": "ls", "timeout_s": "٣"})),
            None
        );
        assert!(invalid_arguments("bash", &json!({"command": "ls", "timeout_s": ""})).is_some());
        assert!(invalid_arguments("bash", &json!({"command": "ls", "timeout_s": "1e3"})).is_some());
    }
}

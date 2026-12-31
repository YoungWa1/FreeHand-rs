use super::*;

#[test]
fn python_truthiness_matches_json_truthiness() {
    assert!(!truthy(&Value::Null));
    assert!(!truthy(&Value::Bool(false)));
    assert!(!truthy(&Value::Number(0.into())));
    assert!(!truthy(&Value::String(String::new())));
    assert!(!truthy(&Value::Array(vec![])));
    assert!(!truthy(&Value::Object(Map::new())));
    assert!(truthy(&Value::Bool(true)));
    assert!(truthy(&Value::String("x".into())));
    assert!(truthy(&Value::Array(vec![Value::Null])));
}

#[test]
fn error_status_follows_int_or_400() {
    assert_eq!(status_code(None), 400);
    assert_eq!(status_code(Some(&Value::Null)), 400);
    assert_eq!(status_code(Some(&Value::Number(0.into()))), 400);
    assert_eq!(status_code(Some(&Value::Number(401.into()))), 401);
    assert_eq!(status_code(Some(&Value::String("403".into()))), 403);
    assert_eq!(status_code(Some(&Value::String(" 403 ".into()))), 403);
    assert_eq!(status_code(Some(&Value::Bool(true))), 1);
    assert_eq!(status_code(Some(&Value::String("nope".into()))), 400);
    assert_eq!(status_code(Some(&Value::Number(70_000.into()))), 400);
}

#[test]
fn python_str_renders_scalars_like_str() {
    assert_eq!(python_str(&Value::String("x".into())), "x");
    assert_eq!(python_str(&Value::Null), "None");
    assert_eq!(python_str(&Value::Bool(true)), "True");
    assert_eq!(python_str(&Value::Number(7.into())), "7");
}

#[test]
fn request_line_puts_operation_first_and_data_after_it() {
    let mut data = Map::new();
    data.insert("model".to_string(), Value::String("gpt".into()));
    let line = wire::request_line("call", Some(&data));
    assert!(line.starts_with("{\"operation\":\"call\",\"model\":\"gpt\"}"), "{line}");
    assert!(line.ends_with('\n'));
    assert_eq!(line.matches('\n').count(), 1);
}

#[test]
fn request_line_overrides_operation_from_data_like_a_python_dict() {
    let mut data = Map::new();
    data.insert("operation".to_string(), Value::String("status".into()));
    let line = wire::request_line("call", Some(&data));
    assert!(line.starts_with("{\"operation\":\"status\"}"), "{line}");
}

#[test]
fn classify_prefers_error_over_result() {
    let value: Value = serde_json::json!({"error": "boom", "status": 401, "result": 1});
    assert_eq!(
        wire::classify(&value),
        wire::Message::Error {
            message: "boom".to_string(),
            status: 401
        }
    );
    let event: Value = serde_json::json!({"event": "response.output_text.delta", "data": {"delta": "x"}});
    assert_eq!(
        wire::classify(&event),
        wire::Message::Event {
            event: "response.output_text.delta",
            data: event.get("data")
        }
    );
    let login: Value = serde_json::json!({"login": {"url": "https://github.com/login/device", "code": "ABCD"}});
    assert_eq!(
        wire::classify(&login),
        wire::Message::Login(login.get("login").unwrap())
    );
}

#[test]
fn wire_names_are_the_frozen_protocol_names() {
    assert_eq!(wire::OPERATIONS, ["login", "logout", "status", "models", "call"]);
    assert_eq!(wire::EVENT, "event");
    assert_eq!(wire::LOGIN_EVENT, "login");
    assert_eq!(wire::STATUS_CODE, "status");
    assert_eq!(wire::ERROR, "error");
    assert_eq!(wire::RESULT, "result");
    assert_eq!(
        wire::ERROR_NOT_SIGNED_IN,
        "Not signed in with GitHub Copilot. Run `freehand login copilot`."
    );
    assert!(wire::ERROR_POLICY.ends_with("use an approved Copilot client instead."));
}

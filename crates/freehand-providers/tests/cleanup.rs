//! M2 reconciliation for the transcript cleanup helpers.
//!
//! `tests/fixtures/cleanup_cases.json` is generated from the Python runtime, never written by hand: run
//! `python tests/fixtures/gen_cleanup_cases.py` with a Python that imports the upstream source, and it drives each
//! upstream method with the exact inputs below and records what `providers.py` returned.
//!
//! Each case names the provider API, the upstream method (`digest`, `strip_images`, `strip_reasoning`,
//! `pair_calls`, `open_calls`) and carries its exact input and output. The comparison walks both values so a failure
//! names the field that diverged, and object key order is part of the contract (`serde_json` runs with
//! `preserve_order`, as Python dicts are insertion ordered).

use freehand_providers::cleanup::{Cleanup, IMAGE_REMOVED};
use freehand_providers::convert::Api;
use serde_json::{json, Value};

fn fixtures() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cleanup_cases.json");
    let text = std::fs::read_to_string(path).expect("fixture file");
    serde_json::from_str(&text).expect("fixture is JSON")
}

fn api(name: &str) -> Api {
    match name {
        "openai-responses" => Api::Responses,
        "openai-chat" => Api::Chat,
        "anthropic" => Api::Anthropic,
        other => panic!("unknown api {other:?}"),
    }
}

fn cases<'a>(fixture: &'a Value, op: &str) -> Vec<&'a Value> {
    fixture["cases"]
        .as_array()
        .expect("cases is a list")
        .iter()
        .filter(|case| case["op"] == op)
        .collect()
}

fn text<'a>(case: &'a Value, key: &str) -> &'a str {
    case[key].as_str().unwrap_or_else(|| panic!("{key} is a string"))
}

fn items(case: &Value) -> Vec<Value> {
    case["items_in"]
        .as_array()
        .unwrap_or_else(|| panic!("{} has items_in", case["name"]))
        .clone()
}

/// Compare two values field by field, reporting the path and the key order where they diverge.
fn assert_same(actual: &Value, expected: &Value, path: &str) {
    match (actual, expected) {
        (Value::Object(a), Value::Object(b)) => {
            let a_keys: Vec<_> = a.keys().collect();
            let b_keys: Vec<_> = b.keys().collect();
            assert_eq!(a_keys, b_keys, "keys or their key order differ at {path}");
            for (key, expected_value) in b {
                assert_same(&a[key], expected_value, &format!("{path}.{key}"));
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "array length differs at {path}");
            for (i, (actual_value, expected_value)) in a.iter().zip(b).enumerate() {
                assert_same(actual_value, expected_value, &format!("{path}[{i}]"));
            }
        }
        _ => assert_eq!(actual, expected, "value differs at {path}"),
    }
}

fn case_name(case: &Value) -> &str {
    text(case, "name")
}

#[test]
fn digest_cases_match_upstream() {
    let fixture = fixtures();
    let selected = cases(&fixture, "digest");
    assert!(selected.len() >= 5, "digest coverage");

    for case in selected {
        let cleanup = Cleanup::new(api(text(case, "api")));
        let keep = case["keep_reasoning"].as_bool().unwrap_or(true);
        let digest = cleanup.digest(&case["resp"], keep);
        let actual = json!({
            "items": digest.items,
            "calls": digest.calls,
            "text": digest.text,
        });
        assert_same(&actual, &case["want"], case_name(case));
    }
}

#[test]
fn strip_images_cases_match_upstream() {
    let fixture = fixtures();
    let selected = cases(&fixture, "strip_images");
    assert!(selected.len() >= 3, "strip_images coverage");

    for case in selected {
        let cleanup = Cleanup::new(api(text(case, "api")));
        let mut changed = items(case);
        let removed = cleanup.strip_images(&mut changed);
        let actual = json!({"items": changed, "count": removed.len()});
        assert_same(&actual, &case["want"], case_name(case));
    }
}

#[test]
fn strip_reasoning_cases_match_upstream() {
    let fixture = fixtures();
    let selected = cases(&fixture, "strip_reasoning");
    assert!(selected.len() >= 3, "strip_reasoning coverage");

    for case in selected {
        let cleanup = Cleanup::new(api(text(case, "api")));
        let mut changed = items(case);
        let removed = cleanup.strip_reasoning(&mut changed);
        let actual = json!({"items": changed, "count": removed});
        assert_same(&actual, &case["want"], case_name(case));
    }
}

#[test]
fn pair_calls_cases_match_upstream() {
    let fixture = fixtures();
    let selected = cases(&fixture, "pair_calls");
    assert!(selected.len() >= 5, "pair_calls coverage");

    for case in selected {
        let cleanup = Cleanup::new(api(text(case, "api")));
        let mut changed = items(case);
        let added = cleanup.pair_calls(&mut changed, text(case, "text"));
        let actual = json!({"items": changed, "count": added});
        assert_same(&actual, &case["want"], case_name(case));
    }
}

#[test]
fn open_calls_cases_match_upstream() {
    let fixture = fixtures();
    let selected = cases(&fixture, "open_calls");
    assert!(selected.len() >= 3, "open_calls coverage");

    for case in selected {
        let cleanup = Cleanup::new(api(text(case, "api")));
        let open = cleanup.open_calls(&items(case));
        let actual = json!({"ids": open});
        assert_same(&actual, &case["want"], case_name(case));
    }
}

#[test]
fn the_fixture_covers_every_operation_and_format() {
    let fixture = fixtures();
    let all = fixture["cases"].as_array().expect("cases is a list");
    assert!(all.len() >= 10, "at least ten cases, got {}", all.len());
    for op in ["digest", "strip_images", "strip_reasoning", "pair_calls", "open_calls"] {
        assert!(!cases(&fixture, op).is_empty(), "no case for {op}");
    }
    for name in ["openai-responses", "openai-chat", "anthropic"] {
        assert!(all.iter().any(|case| case["api"] == name), "no case for {name}");
    }
    assert_eq!(
        fixture["image_removed"].as_str().unwrap_or_default(),
        IMAGE_REMOVED,
        "the marker text is part of the transcript contract"
    );
}

#[test]
fn strip_images_returns_the_parts_it_removed() {
    let cleanup = Cleanup::new(Api::Responses);
    let mut transcript = vec![json!({
        "type": "message",
        "role": "user",
        "content": [
            {"type": "input_text", "text": "look"},
            {"type": "input_image", "image_url": "data:image/png;base64,AAA"},
            {"type": "input_image", "image_url": "data:image/png;base64,BBB"}
        ]
    })];
    let removed = cleanup.strip_images(&mut transcript);
    assert_eq!(removed.len(), 2);
    assert_eq!(removed[0]["image_url"], "data:image/png;base64,AAA");
    assert_eq!(removed[1]["image_url"], "data:image/png;base64,BBB");
    assert_eq!(transcript[0]["content"][1]["type"], "input_text");
    assert_eq!(transcript[0]["content"][1]["text"], IMAGE_REMOVED);
}

#[test]
fn chat_strip_images_recognizes_every_wrapper() {
    // R-06 (`providers.Anthropic.materialize_images.image`): `image_url`, `input_image` and `image` all count, wherever the block sits.
    let cleanup = Cleanup::new(Api::Chat);
    let mut transcript = vec![
        json!({"role": "user", "content": [
            {"type": "text", "text": "look"},
            {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
            {"type": "input_image", "image_url": "https://example.com/b.png"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAA"}}
        ]}),
        // A string content is not a content list and stays as it is (upstream skips it).
        json!({"role": "user", "content": "plain"}),
    ];
    let removed = cleanup.strip_images(&mut transcript);
    assert_eq!(removed.len(), 3);
    assert_eq!(removed[0]["type"], "image_url");
    assert_eq!(removed[1]["type"], "input_image");
    assert_eq!(removed[2]["type"], "image");
    let content = transcript[0]["content"].as_array().unwrap();
    assert_eq!(content.len(), 4);
    for item in &content[1..4] {
        assert_eq!(item, &json!({"type": "text", "text": IMAGE_REMOVED}));
    }
    assert_eq!(transcript[1]["content"], "plain");
}

#[test]
fn pair_calls_closes_what_open_calls_reports() {
    for api in [Api::Responses, Api::Chat, Api::Anthropic] {
        let cleanup = Cleanup::new(api);
        let mut transcript = match api {
            Api::Responses => vec![
                json!({"type": "function_call", "call_id": "c1", "name": "bash", "arguments": "{}"}),
                json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "x"}]}),
            ],
            Api::Chat => vec![
                json!({"role": "assistant", "content": null,
                       "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "bash"}}]}),
                json!({"role": "user", "content": "x"}),
            ],
            Api::Anthropic => vec![
                json!({"role": "assistant", "content": [
                    {"type": "tool_use", "id": "c1", "name": "bash", "input": {}}
                ]}),
                json!({"role": "user", "content": [{"type": "text", "text": "x"}]}),
            ],
        };
        assert_eq!(cleanup.open_calls(&transcript), vec![json!("c1")]);
        assert_eq!(cleanup.pair_calls(&mut transcript, "[harness] stopped"), 1);
        assert!(
            cleanup.open_calls(&transcript).is_empty(),
            "pair_calls must close every call it reported for {}",
            api.name()
        );
    }
}

#[test]
fn responses_digest_writes_an_explicit_null_id() {
    let cleanup = Cleanup::new(Api::Responses);
    let resp = json!({"output": [{"type": "message", "role": "assistant",
                                 "content": [{"type": "output_text", "text": "hi"}]}]});
    let digest = cleanup.digest(&resp, true);
    let message = digest.items[0].as_object().expect("message object");
    assert!(message.contains_key("id"), "`id` is written even when absent");
    assert_eq!(message["id"], Value::Null);
    assert_eq!(
        message.keys().map(String::as_str).collect::<Vec<_>>(),
        ["type", "role", "id", "content"]
    );
}

#[test]
fn chat_digest_falls_back_to_an_empty_assistant_message() {
    let cleanup = Cleanup::new(Api::Chat);
    let digest = cleanup.digest(&json!({}), true);
    assert_eq!(digest.items, vec![json!({"role": "assistant", "content": ""})]);
    assert!(digest.calls.is_empty());
    assert_eq!(digest.text, "");
}

#[test]
fn anthropic_digest_serialises_calls_like_python_json() {
    let cleanup = Cleanup::new(Api::Anthropic);
    let resp = json!({
        "output": [{"type": "tool_use", "id": "t1", "name": "bash", "input": {"a": 1, "b": [true, null]}}],
        "stop_reason": "max_tokens"
    });
    let digest = cleanup.digest(&resp, true);
    let call = digest.calls[0].as_object().expect("call object");
    assert_eq!(
        call.keys().map(String::as_str).collect::<Vec<_>>(),
        ["call_id", "name", "arguments", "invalid"]
    );
    assert_eq!(call["arguments"], json!("{\"a\": 1, \"b\": [true, null]}"));
    assert_eq!(
        call["invalid"],
        json!("the response was cut off before this call was complete; it was not run")
    );
}

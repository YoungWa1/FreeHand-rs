//! M2 reconciliation for the transcript conversions.
//!
//! `tests/fixtures/convert_cases.json` is generated from the Python runtime, not written by hand. Reproduce it
//! with `tests/fixtures/gen_convert_cases.py`:
//!
//! ```text
//! set PYTHONPATH=E:\Agent\FreeHand\src
//! E:\Agent\FreeHand\.venv\Scripts\python.exe gen_convert_cases.py convert_cases.json
//! ```
//!
//! Each case names the upstream function (`providers.to_anthropic`, `providers.to_responses`,
//! `providers.responses_to_chat`, `providers.chat_to_responses`) and carries its exact input and output. The
//! comparison walks both values so a failure names the field that diverged, and object key order is part of the
//! contract (Python dicts are insertion ordered, and `serde_json` runs with `preserve_order`).

use freehand_providers::convert::{chat_to_responses, convert, responses_to_chat, to_anthropic, to_responses, Api};
use freehand_providers::jsonpy;
use serde_json::Value;

fn fixtures() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/convert_cases.json");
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

fn case<'a>(fixture: &'a Value, name: &str) -> &'a Value {
    fixture["cases"]
        .as_array()
        .expect("cases is a list")
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("no case named {name}"))
}

fn convert_case<'a>(fixture: &'a Value, name: &str) -> &'a Value {
    fixture["convert"]
        .as_array()
        .expect("convert is a list")
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("no convert case named {name}"))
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

/// Run one fixture case through the function it names and compare the whole result.
fn run_case(fixture: &Value, name: &str) {
    let entry = case(fixture, name);
    let input = entry["input"].as_array().expect("input is a list");
    let expected = &entry["expected"];
    let function = entry["fn"].as_str().expect("fn name");
    let actual = match function {
        "to_anthropic" => to_anthropic(input),
        "to_responses" => to_responses(input),
        "responses_to_chat" => responses_to_chat(input),
        "chat_to_responses" => chat_to_responses(input),
        other => panic!("unknown function {other:?}"),
    };
    assert_same(&Value::Array(actual.clone()), expected, name);
    // A second pass over the exact JSON spelling: `jsonpy::dumps` writes Python's separators in map order, so this
    // also catches a value that is equal but spelled differently (1 vs 1.0, `\u4e2d` vs the character).
    assert_eq!(
        jsonpy::dumps(&Value::Array(actual)),
        jsonpy::dumps(expected),
        "JSON spelling differs for {name}"
    );
}

fn run_convert_case(fixture: &Value, name: &str) {
    let entry = convert_case(fixture, name);
    let input = entry["input"].as_array().expect("input is a list");
    let src = api(entry["src"].as_str().expect("src"));
    let dst = api(entry["dst"].as_str().expect("dst"));
    let same_format = entry["same_format"].as_bool().expect("same_format flag");
    let actual = convert(input, src, dst);
    if same_format {
        assert!(
            actual.is_none(),
            "{name}: same-format conversion must be None (upstream returns the input list)"
        );
    } else {
        let actual = actual.unwrap_or_else(|| panic!("{name}: expected a converted transcript"));
        assert_same(&Value::Array(actual.clone()), &entry["expected"], name);
        assert_eq!(
            jsonpy::dumps(&Value::Array(actual)),
            jsonpy::dumps(&entry["expected"]),
            "JSON spelling differs for {name}"
        );
    }
}

#[test]
fn fixture_covers_every_function_and_format() {
    let fixture = fixtures();
    let cases = fixture["cases"].as_array().expect("cases is a list");
    for function in ["to_anthropic", "to_responses", "responses_to_chat", "chat_to_responses"] {
        assert!(
            cases.iter().any(|entry| entry["fn"] == function),
            "no fixture case exercises {function}"
        );
    }
    // The six groups the task names: plain text both ways, images, calls, results, system placement, convert None.
    let names: Vec<&str> = cases.iter().filter_map(|entry| entry["name"].as_str()).collect();
    for required in [
        "anthropic_text",
        "anthropic_images",
        "anthropic_calls",
        "anthropic_outputs",
        "responses_text",
        "responses_images",
        "responses_tool_result",
        "chat_text",
        "chat_images",
        "chat_calls",
        "responses_from_chat",
    ] {
        assert!(names.contains(&required), "fixture is missing the {required} case");
    }
    assert_eq!(fixture["convert"].as_array().expect("convert is a list").len(), 9);
}

#[test]
fn to_anthropic_plain_text_and_system_placement() {
    let fixture = fixtures();
    // developer/system items become whole `system` messages (not merged, not a top-level `system` field);
    // reasoning is dropped; a refusal becomes ordinary text.
    run_case(&fixture, "anthropic_text");
    let out = to_anthropic(case(&fixture, "anthropic_text")["input"].as_array().unwrap());
    assert_eq!(out[0]["role"], "system");
    assert_eq!(out[0]["content"], "You are terse.");
    assert_eq!(
        out[1]["content"][1],
        serde_json::json!({"type": "text", "text": "I cannot."})
    );
    assert_eq!(out.len(), 6, "reasoning and the empty assistant message leave no trace");
}

#[test]
fn to_anthropic_image_parts() {
    let fixture = fixtures();
    // `input_image`/`image_url` -> `image` with a `source` block; a non-data URL degrades to a text note.
    run_case(&fixture, "anthropic_images");
    let out = to_anthropic(case(&fixture, "anthropic_images")["input"].as_array().unwrap());
    let blocks = out[0]["content"].as_array().unwrap();
    assert_eq!(blocks[0]["source"]["type"], "base64");
    assert_eq!(
        blocks[2]["type"], "text",
        "an http image cannot become an Anthropic image block"
    );
}

#[test]
fn to_anthropic_function_calls_and_id_rewriting() {
    let fixture = fixtures();
    // `function_call` -> `tool_use`, adjacent assistant blocks merge, arguments parse to an object (bad JSON -> {}).
    run_case(&fixture, "anthropic_calls");
    let out = to_anthropic(case(&fixture, "anthropic_calls")["input"].as_array().unwrap());
    assert_eq!(out.len(), 2, "all five calls merge into one assistant message");
    let ids: Vec<&str> = out[1]["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["id"].as_str().unwrap())
        .collect();
    // `call_abc` is already legal, the second occurrence reuses the mapping, everything else is rewritten.
    assert_eq!(ids[0], "call_abc");
    assert_eq!(ids[3], "call_abc");
    assert_ne!(ids[1], "call|with|pipes");
    assert!(
        ids[1].len() <= 64
            && ids[1]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
    assert!(ids[2].starts_with("cccccccccccccccccccccccccccccccccccccccccccccccc_"));
    assert_eq!(
        out[1]["content"][2]["input"],
        serde_json::json!({}),
        "a non-object argument list becomes {{}}"
    );
}

#[test]
fn to_anthropic_function_call_outputs() {
    let fixture = fixtures();
    // `function_call_output` -> `tool_result`; a list output becomes a block list, an empty one becomes "".
    run_case(&fixture, "anthropic_outputs");
    let out = to_anthropic(case(&fixture, "anthropic_outputs")["input"].as_array().unwrap());
    assert_eq!(out[1]["content"][0]["content"], "done");
    assert_eq!(out[2]["content"][0]["content"][1]["type"], "image");
    assert_eq!(
        out[3]["content"][0]["content"], "",
        "empty output degrades to an empty string"
    );
}

#[test]
fn to_responses_text_and_tools() {
    let fixture = fixtures();
    // system -> a developer item, text+tool_use interleave into messages and `function_call` items, thinking and a
    // stray developer role are dropped.
    run_case(&fixture, "responses_text");
    let out = to_responses(case(&fixture, "responses_text")["input"].as_array().unwrap());
    assert_eq!(out[0]["role"], "developer");
    assert_eq!(out[2]["content"][0]["type"], "output_text");
    assert_eq!(out[3]["type"], "function_call");
    // Non-ASCII arguments are spelled with `\uXXXX`, as `json.dumps` does by default.
    assert_eq!(out[5]["arguments"], "{\"note\": \"\\u4e2d\\u6587\", \"n\": 1}");
    assert!(!out
        .iter()
        .any(|item| item["role"] == "developer" && item["content"][0]["text"] == "dropped on the floor"));
}

#[test]
fn to_responses_image_parts() {
    let fixture = fixtures();
    // Anthropic `image` with a base64 source is rebuilt as a data URL (`None` for missing fields), anything else
    // becomes the text note; `image_url` accepts a string or `{"url": ...}` and stringifies a non-string URL.
    run_case(&fixture, "responses_images");
    let out = to_responses(case(&fixture, "responses_images")["input"].as_array().unwrap());
    let parts = out[0]["content"].as_array().unwrap();
    assert_eq!(parts[0]["image_url"], "data:image/png;base64,EE");
    assert_eq!(parts[2]["image_url"], "data:image/png;base64,None");
    assert_eq!(
        parts[parts.len() - 1]["image_url"],
        "7",
        "a numeric URL is stringified, not dropped"
    );
}

#[test]
fn to_responses_tool_result_images() {
    let fixture = fixtures();
    // A `tool_result` becomes `function_call_output`; an image inside it is split out into a following user message.
    run_case(&fixture, "responses_tool_result");
    let out = to_responses(case(&fixture, "responses_tool_result")["input"].as_array().unwrap());
    assert_eq!(out[1]["output"], "inner");
    assert_eq!(out[2]["role"], "user");
    assert_eq!(out[2]["content"][0]["type"], "input_image");
    assert_eq!(out[3]["output"], "");
}

#[test]
fn responses_to_chat_text_and_system_notes() {
    let fixture = fixtures();
    // A developer item becomes a user note, all-text user parts collapse into one string, adjacent assistant
    // messages concatenate, and reasoning is dropped.
    run_case(&fixture, "chat_text");
    let out = responses_to_chat(case(&fixture, "chat_text")["input"].as_array().unwrap());
    assert_eq!(out[0], serde_json::json!({"role": "user", "content": "sys"}));
    assert_eq!(out[1]["content"], "ab");
    assert_eq!(out[2]["content"], "onetwo");
    assert_eq!(
        out[4]["content"], "",
        "an empty user content list still yields an empty message"
    );
}

#[test]
fn responses_to_chat_images() {
    let fixture = fixtures();
    // A user content list with an image keeps the block list: `input_image` -> `image_url` with a `{"url": ...}`.
    run_case(&fixture, "chat_images");
    let out = responses_to_chat(case(&fixture, "chat_images")["input"].as_array().unwrap());
    assert_eq!(out[0]["content"][1]["type"], "image_url");
    assert_eq!(out[0]["content"][1]["image_url"]["url"], "data:image/png;base64,HH");
}

#[test]
fn responses_to_chat_calls_and_outputs() {
    let fixture = fixtures();
    // `function_call` -> a `tool_calls[]` entry on the previous assistant message, `function_call_output` -> role
    // `tool`, and a call with no assistant before it starts one with an empty string content.
    run_case(&fixture, "chat_calls");
    let out = responses_to_chat(case(&fixture, "chat_calls")["input"].as_array().unwrap());
    assert_eq!(out[0]["tool_calls"].as_array().unwrap().len(), 2);
    assert_eq!(
        out[0]["tool_calls"][1]["function"]["name"], "",
        "a missing name becomes an empty string"
    );
    assert_eq!(out[0]["tool_calls"][1]["function"]["arguments"], "{}");
    assert_eq!(
        out[1],
        serde_json::json!({"role": "tool", "tool_call_id": "c1", "content": "res"})
    );
    assert_eq!(out[3]["content"], "");
    assert_eq!(out[3]["tool_calls"].as_array().unwrap().len(), 1);
}

#[test]
fn chat_to_responses_text_calls_and_outputs() {
    let fixture = fixtures();
    // system/developer both become developer items, an empty string user still yields a message, assistant text
    // becomes `output_text` plus one `function_call` per tool_call, and role `tool` becomes the output item.
    run_case(&fixture, "responses_from_chat");
    let out = chat_to_responses(case(&fixture, "responses_from_chat")["input"].as_array().unwrap());
    assert_eq!(out[0]["role"], "developer");
    assert_eq!(out[1]["role"], "developer");
    assert_eq!(out[3]["content"][0]["text"], "", "an empty user string is not skipped");
    assert_eq!(
        out[5]["content"][0]["text"], "thinking out",
        "reasoning_content is dropped, content kept"
    );
    assert_eq!(out[6]["call_id"], "c1");
    assert_eq!(out[7]["arguments"], "{}", "a missing arguments field defaults to {{}}");
    assert_eq!(out[9]["output"], "out");
    assert_eq!(out[10]["output"], "blocky");
}

#[test]
fn convert_same_format_is_none() {
    let fixture = fixtures();
    // Same format: upstream hands back the same list; the Rust contract reports "nothing to do".
    for name in ["same_responses", "same_chat", "same_anthropic"] {
        let entry = convert_case(&fixture, name);
        assert!(entry["same_format"].as_bool().unwrap());
        let items = entry["input"].as_array().unwrap();
        assert!(convert(
            items,
            api(entry["src"].as_str().unwrap()),
            api(entry["dst"].as_str().unwrap())
        )
        .is_none());
    }
}

#[test]
fn convert_cross_format_routing() {
    let fixture = fixtures();
    // Conversion is a dogleg through Responses, so every pair of distinct formats must round-trip through the
    // fixtures generated from `providers.convert`.
    for name in [
        "responses_to_anthropic",
        "responses_to_chat",
        "chat_to_responses",
        "chat_to_anthropic",
        "anthropic_to_chat",
        "anthropic_to_responses",
    ] {
        run_convert_case(&fixture, name);
    }
}

#[test]
fn api_names_match_the_config_spelling() {
    assert_eq!(Api::Responses.name(), "openai-responses");
    assert_eq!(Api::Chat.name(), "openai-chat");
    assert_eq!(Api::Anthropic.name(), "anthropic");
}

/// `test_copilot.test_provider_real_freehand_loop_executes_bash_and_sees_edited_transcript`: a Copilot transcript converts to each of the three formats and back unchanged.
///
/// `providers.convert` names Copilot Chat-shaped on both sides (`providers.Copilot`), which is exactly what
/// [`Api::from_provider_name`] reports. Upstream's same-format step is a no-op returning the list, which this crate's
/// `convert` contract spells as `None`; the two cross-format legs are compared as a round trip.
#[test]
fn copilot_transcripts_convert_to_other_providers_and_back() {
    let items = vec![serde_json::json!({"role": "user", "content": "hello"})];

    // The name mapping itself, including the unknown/empty cases (upstream: `src not in PROVIDERS` -> None).
    assert_eq!(Api::from_provider_name("copilot"), Some(Api::Chat));
    assert_eq!(Api::from_provider_name("openai-chat"), Some(Api::Chat));
    assert_eq!(Api::from_provider_name("openai-responses"), Some(Api::Responses));
    assert_eq!(Api::from_provider_name("anthropic"), Some(Api::Anthropic));
    assert_eq!(Api::from_provider_name(""), None);
    assert_eq!(Api::from_provider_name("bogus"), None);

    let source = Api::from_provider_name("copilot").unwrap();
    for target in [Api::Chat, Api::Responses, Api::Anthropic] {
        if target == source {
            // Copilot and `openai-chat` share one transcript format: upstream returns the list untouched, which this
            // crate's `convert` contract spells as "nothing to do" (`None`).
            assert!(convert(&items, source, target).is_none());
            continue;
        }
        // copilot -> target: a Chat-shaped source, so the dogleg starts at `chat_to_responses`.
        let converted = convert(&items, source, target).expect("a different format converts");
        // target -> copilot: the same leg back, ending in `responses_to_chat` for Copilot.
        let back = convert(&converted, target, source).expect("a different format converts back");
        assert_eq!(back, items, "copilot -> {} -> copilot", target.name());
    }
}

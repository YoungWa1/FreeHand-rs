//! M2 reconciliation for the Anthropic prompt-cache breakpoints and the Messages stream relay.
//!
//! `tests/fixtures/anthropic_cache_cases.json` is generated from the Python runtime, never written by hand: a
//! throwaway generator drives `Anthropic.cache_points`, `calltrace.mark_cache_points`,
//! `_chat_mark_anthropic_cache` and `Anthropic.relay` with the exact inputs recorded in the fixture and stores what
//! they returned. Reproduce it with the venv interpreter and `PYTHONPATH=E:\Agent\FreeHand\src`.
//!
//! Every case carries its exact input and output, and the comparison walks both values, so a failure names the case
//! that diverged. Object key order is part of the contract (`serde_json` runs with `preserve_order`, as Python
//! dicts are insertion ordered).

use freehand_providers::anthropic_cache::{
    cache_points, mark_cache_points, openrouter_cache_control, Relay, RelayEmit, CACHE_BREAKPOINTS, REQUEST_ENDS,
};
use serde_json::{json, Map, Value};

fn fixtures() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/anthropic_cache_cases.json");
    let text = std::fs::read_to_string(path).expect("fixture file");
    serde_json::from_str(&text).expect("fixture is JSON")
}

fn cases<'a>(fixture: &'a Value, key: &str) -> &'a [Value] {
    fixture[key].as_array().unwrap_or_else(|| panic!("{key} is a list"))
}

fn name(case: &Value) -> &str {
    case["name"].as_str().expect("case has a name")
}

fn indices(value: &Value) -> Vec<usize> {
    value
        .as_array()
        .expect("a list of indices")
        .iter()
        .map(|entry| entry.as_u64().expect("an index") as usize)
        .collect()
}

fn messages(case: &Value) -> Vec<Value> {
    case["messages"].as_array().expect("messages is a list").clone()
}

fn emit_value(emit: &RelayEmit) -> Value {
    match emit {
        RelayEmit::Stream { event, data } => json!({"emit": "stream", "event": event, "data": data}),
        RelayEmit::CheckCancel => json!({"emit": "check_cancel"}),
    }
}

fn kinds_value(relay: &Relay) -> Value {
    let map: Map<String, Value> = relay
        .kinds()
        .iter()
        .map(|(index, kind)| (index.to_string(), Value::String(kind.clone())))
        .collect();
    Value::Object(map)
}

#[test]
fn cache_points_match_upstream_for_every_case() {
    let fixture = fixtures();
    let mut seen = 0;
    for case in cases(&fixture, "cache_points") {
        let ends = indices(&case["ends"]);
        let messages = messages(case);
        let expected = indices(&case["expected"]);
        assert_eq!(
            cache_points(&ends, &messages),
            expected,
            "cache_points diverged for {:?}",
            name(case)
        );
        seen += 1;
    }
    assert!(seen >= 8, "the fixture covers every rule, not just a few");
}

#[test]
fn mark_cache_points_puts_the_breakpoint_on_the_last_block_of_each_point() {
    let fixture = fixtures();
    for case in cases(&fixture, "mark_cache_points") {
        let mut input = messages(case);
        let points = indices(&case["points"]);
        mark_cache_points(&mut input, &points);
        assert_eq!(
            Value::Array(input),
            case["expected"],
            "mark_cache_points diverged for {:?}",
            name(case)
        );
    }
}

#[test]
fn the_points_fed_to_mark_reproduce_the_python_marked_messages() {
    // `expected_marked` is `calltrace.mark_cache_points(messages, cache_points(...))`: the composed production path
    // (`providers.Anthropic.cache_points`), checked against this module's two functions end to end.
    let fixture = fixtures();
    for case in cases(&fixture, "cache_points") {
        let mut input = messages(case);
        let points = cache_points(&indices(&case["ends"]), &input);
        mark_cache_points(&mut input, &points);
        assert_eq!(
            Value::Array(input),
            case["expected_marked"],
            "the composed path diverged for {:?}",
            name(case)
        );
    }
}

#[test]
fn mark_cache_points_leaves_its_input_alone_when_there_is_nothing_to_mark() {
    let mut input = vec![json!({"role": "user", "content": [{"type": "text", "text": "a"}]})];
    let before = input.clone();
    mark_cache_points(&mut input, &[]);
    assert_eq!(input, before);
    // An out-of-range point is ignored, never a panic: production points always come from this same list.
    mark_cache_points(&mut input, &[99]);
    assert_eq!(input, before);
}

#[test]
fn openrouter_cache_control_matches_upstream_for_string_and_list_content() {
    let fixture = fixtures();
    let mut shapes = Vec::new();
    for case in cases(&fixture, "openrouter") {
        assert_eq!(
            Value::Array(openrouter_cache_control(&messages(case))),
            case["expected"],
            "openrouter cache_control diverged for {:?}",
            name(case)
        );
        shapes.push(name(case));
    }
    assert!(
        shapes.iter().any(|n| n.contains("string")),
        "a string content case is covered"
    );
    assert!(
        shapes.iter().any(|n| n.contains("list")),
        "a list content case is covered"
    );
}

#[test]
fn relay_matches_upstream_event_by_event() {
    let fixture = fixtures();
    for case in cases(&fixture, "relay") {
        let mut relay = Relay::new();
        let mut emitted = Vec::new();
        for event in case["events"].as_array().expect("events is a list") {
            for emit in relay.relay(event) {
                emitted.push(emit_value(&emit));
            }
        }
        let cancels = emitted.iter().filter(|emit| emit["emit"] == "check_cancel").count();
        assert_eq!(
            Value::Array(emitted),
            case["expected_emits"],
            "relay diverged for {:?}",
            name(case)
        );
        assert_eq!(
            kinds_value(&relay),
            case["expected_kinds"],
            "relay kinds diverged for {:?}",
            name(case)
        );
        assert_eq!(
            cancels as u64,
            case["expected_cancel_calls"].as_u64().expect("a count"),
            "relay cancellation checkpoints diverged for {:?}",
            name(case)
        );
    }
}

#[test]
fn relay_kinds_are_its_only_state() {
    // A fresh relay knows no block types, so a stop at an index it never saw is an output item, not a reasoning part
    // (`providers.get`: `kinds.get(event.index)` returning None takes the `else` branch).
    let mut relay = Relay::new();
    assert!(relay.kinds().is_empty());
    assert_eq!(
        relay.relay(&json!({"type": "content_block_stop", "index": 0})),
        vec![RelayEmit::Stream {
            event: "response.output_item.done",
            data: json!({}),
        }]
    );

    // The kind is recorded on start and consulted on stop, whichever indices appear and in whatever order.
    relay.relay(&json!({"type": "content_block_start", "index": 5,
                        "content_block": {"type": "thinking", "thinking": ""}}));
    assert_eq!(relay.kinds().get(&5).map(String::as_str), Some("thinking"));
    assert_eq!(
        relay.relay(&json!({"type": "content_block_stop", "index": 5})),
        vec![RelayEmit::Stream {
            event: "response.reasoning_summary_part.done",
            data: json!({}),
        }]
    );
}

#[test]
fn relay_checks_cancellation_on_every_event_it_does_not_forward() {
    // `message_start`, `message_delta` and `ping` forward nothing but are the cancellation checkpoints that make
    // cancel() effective (`providers.Anthropic.strip_images.clean`, noted at docs/02-runtime-providers.md §12).
    let mut relay = Relay::new();
    for event in [
        json!({"type": "message_start"}),
        json!({"type": "message_delta"}),
        json!({"type": "ping"}),
    ] {
        assert_eq!(relay.relay(&event), vec![RelayEmit::CheckCancel]);
    }
    // A delta the display has no name for is a checkpoint too, never a forwarded event.
    assert_eq!(
        relay.relay(&json!({"type": "content_block_delta", "index": 0,
                            "delta": {"type": "signature_delta", "signature": "s"}})),
        vec![RelayEmit::CheckCancel]
    );
}

#[test]
fn cache_points_respects_the_four_breakpoint_limit_and_the_three_request_ends() {
    assert_eq!(
        CACHE_BREAKPOINTS, 4,
        "the top-level automatic breakpoint is one of the four"
    );
    assert_eq!(REQUEST_ENDS, 3, "agent.request_ends keeps the last three requests");
    // Eight cacheable messages and four request ends: at most 4 - 1 = 3 explicit points survive.
    let messages: Vec<Value> = (0..8)
        .map(|i| {
            json!({"role": if i % 2 == 0 { "user" } else { "assistant" },
                        "content": [{"type": "text", "text": format!("m{i}")}]})
        })
        .collect();
    let points = cache_points(&[2, 4, 6, 8], &messages);
    assert_eq!(points.len(), 3, "the allowance is 4 - 1 - used, used == 0");
    assert_eq!(points, vec![3, 5, 6]);
    // With one existing breakpoint in the transcript only two explicit points remain.
    let mut used_messages = messages.clone();
    used_messages[0]["content"][0]["cache_control"] = json!({"type": "ephemeral"});
    assert_eq!(cache_points(&[2, 4, 6, 8], &used_messages).len(), 2);
}

#[test]
fn cache_points_never_touches_the_final_message() {
    // The final message has the automatic breakpoint, so a single-message request gets no explicit point (L1157),
    // and a long transcript still stops at len - 2.
    assert_eq!(
        cache_points(
            &[1],
            &[json!({"role": "user", "content": [{"type": "text", "text": "a"}]})]
        ),
        Vec::<usize>::new()
    );
    let messages: Vec<Value> = (0..4)
        .map(|i| json!({"role": "user", "content": [{"type": "text", "text": format!("m{i}")}]}))
        .collect();
    assert_eq!(cache_points(&[4], &messages), vec![2]);
}

/// `calltrace.mark_cache_points` merges unconditionally:
/// `content[-1] = {**content[-1], "cache_control": {"type": "ephemeral"}}`, so an existing value is **overwritten**
/// rather than kept. The two behaviours can only differ on an explicitly marked block, and that is exactly the
/// contract an exported function must get right.
#[test]
fn mark_cache_points_overwrites_an_existing_cache_control_like_the_python_merge() {
    let mut input = vec![json!({
        "role": "user",
        "content": [
            {"type": "text", "text": "first"},
            {"type": "text", "text": "last", "cache_control": {"type": "ephemeral", "ttl": "1h"}},
        ],
    })];
    mark_cache_points(&mut input, &[0]);
    assert_eq!(
        input[0]["content"][1]["cache_control"],
        json!({"type": "ephemeral"}),
        "the later key wins, so the older ttl is gone"
    );
    // The block's other fields survive the merge, and the earlier blocks are untouched.
    assert_eq!(input[0]["content"][1]["text"], "last");
    assert_eq!(input[0]["content"][0], json!({"type": "text", "text": "first"}));
    // Only the *last* block is marked, never the message itself and never an earlier block.
    assert!(input[0].get("cache_control").is_none());
    assert!(input[0]["content"][0].get("cache_control").is_none());
}

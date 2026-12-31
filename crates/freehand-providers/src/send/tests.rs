use super::reply::{from_stream_failure, responses_complete};
use super::*;
use crate::chat::py_truthy;
use crate::error::StreamFailure;
use serde_json::{json, Value};

#[test]
fn uuid_normalisation_matches_python() {
    assert_eq!(
        normalize_uuid("urn:uuid:2C8A9B4E-1D3F-4A6B-8C7D-9E0F1A2B3C4D").as_deref(),
        Some("2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d")
    );
    assert_eq!(
        normalize_uuid("{2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d}").as_deref(),
        Some("2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d")
    );
    assert_eq!(normalize_uuid("not-a-uuid"), None);
}

/// `uuid.UUID` deletes every hyphen before validating (`uuid.py:219-222`), strips `{}` at the two ends only, and
/// removes `urn:`/`uuid:` anywhere. So a hyphen's *position* never matters; what matters is 32 hex digits after
/// those three steps. The cases and expectations below were printed by CPython 3.14, not guessed.
#[test]
fn uuid_normalisation_keeps_pythons_rules_and_nothing_wider() {
    const CANONICAL: &str = "2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d";
    let accepts = [
        // The canonical spelling, upper case in, lower case out.
        "2C8A9B4E-1D3F-4A6B-8C7D-9E0F1A2B3C4D",
        // 32 bare digits.
        "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
        // Braces at the ends; `strip` takes any number of them.
        "{2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d}",
        "{{2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d}}",
        // An unbalanced brace is still a brace at the end, so it is stripped.
        "{2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
        "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d}",
        // The URN prefix, and each replacement on its own (Python replaces both individually).
        "urn:uuid:2C8A9B4E-1D3F-4A6B-8C7D-9E0F1A2B3C4D",
        "urn:2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
        "uuid:2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
        // Hyphens anywhere, including none at all and a trailing one: `replace('-', '')` does not care.
        "2c8a9b4e-1d3f4a6b8c7d-9e0f1a2b3c4d",
        "2c8a9b4e1d3f4a6b-8c7d-9e0f1a2b3c4d",
        "2c8a9b4e-1d3f-4a6b-8c7d-9e0f1a2b3c4d-",
    ];
    for raw in accepts {
        assert_eq!(normalize_uuid(raw).as_deref(), Some(CANONICAL), "accepts {raw:?}");
    }

    let rejects = [
        // `strip('{}')` is not `replace`: a brace in the middle stays and breaks the hex.
        "2c8a9b4e{1d3f4a6b8c7d}9e0f1a2b3c4d",
        // No whitespace trimming upstream, so a padded id is not one.
        " 2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d ",
        "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d\n",
        // A brace that is not at an end, and trailing junk after one.
        "{2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d}x",
        // 31 digits, a non-hex digit, empty.
        "2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4",
        "g2c8a9b4e1d3f4a6b8c7d9e0f1a2b3c4d",
        "",
        "urn:uuid:",
        "not-a-uuid",
        "sess-0001",
    ];
    for raw in rejects {
        assert_eq!(normalize_uuid(raw), None, "rejects {raw:?}");
    }
}

/// `check_json_reply` is public contract (`docs/02-runtime-providers.md` §14): the three verdicts, in order.
#[test]
fn check_json_reply_is_the_public_three_verdict_contract() {
    let complete = |data: &Value| data.get("ok").is_some_and(py_truthy);

    // A complete object passes through unchanged.
    let ok = json!({"ok": true, "content": "x"});
    assert_eq!(check_json_reply(ok.clone(), complete).unwrap(), ok);

    // Not an object: an interruption naming the type, `providers.check_json_reply`.
    let error = check_json_reply(json!([1, 2]), complete).unwrap_err();
    assert_eq!(error.status(), 200);
    assert_eq!(error.body(), "the API returned list instead of a response object");

    // An `error` body is a failure, and the code decisive for retries is kept in the rendered line.
    let error = check_json_reply(
        json!({"error": {"type": "rate_limit_error", "message": "slow"}}),
        complete,
    )
    .unwrap_err();
    assert_eq!(error.status(), 200);
    assert!(error.body().starts_with("rate_limit_error: "), "got {}", error.body());

    // An unfinished body is an interruption, cut at 500 characters of the printed source.
    let error = check_json_reply(json!({"ok": false}), complete).unwrap_err();
    assert_eq!(error.status(), 200);
    assert!(
        error.body().starts_with("the API returned an unfinished response: {"),
        "{}",
        error.body()
    );
}

/// `status in ("completed", "incomplete") and isinstance(output, list)` (`providers.Responses.body`).
#[test]
fn responses_complete_needs_a_status_and_an_output_list() {
    // Both statuses are finished, and an array is required.
    assert!(responses_complete(&json!({"status": "completed", "output": []})));
    assert!(responses_complete(
        &json!({"status": "incomplete", "output": [{"type": "message"}]})
    ));
    // Another status, or none, is not.
    assert!(!responses_complete(&json!({"status": "failed", "output": []})));
    assert!(!responses_complete(&json!({"output": []})));
    // `output` must be a list; `null` and scalars are not.
    assert!(!responses_complete(&json!({"status": "completed"})));
    assert!(!responses_complete(&json!({"status": "completed", "output": null})));
    assert!(!responses_complete(&json!({"status": "completed", "output": "text"})));
    assert!(!responses_complete(&json!({"status": "completed", "output": 3})));
    // …and an unfinished body must become a retryable interruption, not a reply.
    let error = check_json_reply(json!({"status": "completed"}), responses_complete).unwrap_err();
    assert!(error.body().contains("unfinished response"), "{}", error.body());
}

/// `send_ws` (`providers._abortable_opener.wrap_create.create`): the frame is the HTTPS body minus `stream`/`background`, plus
/// `"type": "response.create"` as the **last** key (Python assigns into an ordered dict).
#[test]
fn the_socket_frame_is_rewritten_like_python() {
    let body = json!({
        "model": "gpt-6.1",
        "stream": true,
        "background": false,
        "input": [{"role": "user", "content": "hi"}],
    });
    let payload = ws_request_payload(&body);
    assert_eq!(
        payload,
        r#"{"model": "gpt-6.1", "input": [{"role": "user", "content": "hi"}], "type": "response.create"}"#
    );
    // A body that never had the two keys still gains exactly one.
    let payload = ws_request_payload(&json!({"model": "m"}));
    assert_eq!(payload, r#"{"model": "m", "type": "response.create"}"#);
}

/// The stream layer keeps the wait the service asked for (`providers.StreamFailure.__init__`), so the call layer's
/// "came back with a Retry-After" branch can see it.
#[test]
fn a_stream_failures_retry_after_survives() {
    let failure = StreamFailure::new(
        Some("server_overloaded".to_string()),
        r#"{"error":{"code":"server_overloaded","retry_after_ms":2500}}"#,
    );
    let error = from_stream_failure(&failure);
    assert_eq!(error.retry_after(), Some(2.5));
}

use super::*;

/// `HTTPStatusError.retry_after` (`providers.HTTPStatusError`) has to survive the provider boundary: the retry
/// skeleton asks the client for it (`turn.rs` `call_model_with`), so a failure that dropped it made the
/// "the service said when to come back" branches unreachable.
#[test]
fn a_retry_after_survives_the_provider_boundary() {
    let error = freehand_providers::error::ModelError::new(429, "slow down").with_retry_after(Some(7.0));
    let failure = ModelFailure::from_model_error(error);
    assert_eq!(failure.status, 429);
    assert_eq!(failure.retry_after, Some(7.0));
    // No advice stays no advice, so the layer's own exponential delay is used.
    let failure = ModelFailure::from_model_error(freehand_providers::error::ModelError::new(500, "boom"));
    assert_eq!(failure.retry_after, None);
}

/// A reply in the Anthropic transcript shape: one text block and one `tool_use` block.
fn anthropic_reply(stop_reason: Option<&str>) -> ModelReply {
    ModelReply {
        items: vec![json!({
            "role": "assistant",
            "content": [
                {"type": "text", "text": "working"},
                {"type": "tool_use", "id": "tu_1", "name": "bash", "input": {"command": "ls"}},
            ],
        })],
        status: "incomplete".to_string(),
        stop_reason: stop_reason.map(str::to_string),
        ..ModelReply::default()
    }
}

// 1. The four fields that used to be dropped are on the wire object the cleanup layer reads.
#[test]
fn response_carries_the_normalised_fields() {
    let reply = ModelReply {
        items: vec![json!({"type": "message", "role": "assistant", "content": []})],
        status: "incomplete".to_string(),
        incomplete_details: Some(json!({"reason": "length"})),
        refusal: Some(json!({"type": "refusal"})),
        stop_reason: Some("max_tokens".to_string()),
        model: Some("served-model".to_string()),
        ..ModelReply::default()
    };

    let wire = reply.response(Api::Responses);
    assert_eq!(wire["status"], "incomplete");
    assert_eq!(wire["incomplete_details"], json!({"reason": "length"}));
    assert_eq!(wire["refusal"], json!({"type": "refusal"}));
    assert_eq!(wire["stop_reason"], "max_tokens");
    assert_eq!(wire["model"], "served-model");
    assert_eq!(wire["output"].as_array().unwrap().len(), 1);

    // Anthropic keeps content blocks, not the wrapper message; Chat keeps the single message object.
    assert!(reply.response(Api::Anthropic)["output"].is_array());
    assert!(reply.response(Api::Chat)["output"].is_object());
}

// 2. `digest` is the provider crate's implementation, not a second copy: the results are identical and the
//    edge cases that used to live on both sides now have one answer.
#[test]
fn digest_is_delegated_to_cleanup() {
    let reply = ModelReply {
        items: vec![
            json!({"type": "reasoning", "id": "r1", "summary": [], "encrypted_content": "enc", "content": []}),
            json!({"type": "message", "role": "assistant", "id": "m1",
                       "content": [{"type": "output_text", "text": "hi"}]}),
            json!({"type": "function_call", "id": "fc1", "call_id": "c1", "name": "bash",
                       "arguments": ""}),
        ],
        ..ModelReply::default()
    };

    let ours = digest_with(Api::Responses, &reply, false);
    let theirs = Cleanup::new(Api::Responses).digest(&reply.response(Api::Responses), false);
    assert_eq!(ours.items, theirs.items);
    assert_eq!(ours.calls, theirs.calls);
    assert_eq!(ours.reply, theirs.text);

    // `keep_reasoning = false` drops the reasoning item; an empty `arguments` becomes `"{}"`.
    assert!(ours.items.iter().all(|item| item["type"] != "reasoning"));
    assert_eq!(ours.calls[0]["arguments"], "{}");
    assert_eq!(ours.reply, "hi");
}

// 3. A truncated Anthropic `tool_use` carries `invalid`, which is what stops `run_one_call` from running it.
//    Before `stop_reason` travelled with the reply this was always `null` (`cleanup.rs`'s CUT_OFF_CALL was
//    dead code).
#[test]
fn anthropic_cut_off_call_is_marked_invalid() {
    let cut = digest_with(Api::Anthropic, &anthropic_reply(Some("max_tokens")), true);
    let invalid = &cut.calls[0]["invalid"];
    assert!(
        invalid.as_str().is_some_and(|text| text.contains("cut off")),
        "a truncated tool_use must be invalid, got {invalid}"
    );

    let complete = digest_with(Api::Anthropic, &anthropic_reply(None), true);
    assert!(complete.calls[0].get("invalid").is_some());
    assert!(complete.calls[0]["invalid"].is_null());
}

// 4. The provider layer's reply converts without losing a field: this is the link that was missing, and a
//    `From` impl makes the compiler enforce it.
#[test]
fn send_reply_converts_with_every_field() {
    let sent = SendReply {
        items: vec![json!({"type": "message", "role": "assistant", "content": []})],
        usage: json!({"input_tokens": 3}),
        status: "incomplete".to_string(),
        model: Some(json!("served-model")),
        stop_reason: Some("max_tokens".to_string()),
        incomplete_details: Some(json!({"reason": "max_tokens"})),
        refusal: Some(json!({"type": "refusal"})),
        steered: Vec::new(),
        provider_context_window: Some(200000),
        provider_context_tokens: Some(1234),
        input_transformations: None,
    };
    let reply: ModelReply = sent.into();
    assert_eq!(reply.provider_context_window, Some(200000));
    assert_eq!(reply.provider_context_tokens, Some(1234));
    assert_eq!(reply.model.as_deref(), Some("served-model"));
    assert_eq!(reply.stop_reason.as_deref(), Some("max_tokens"));
    assert_eq!(reply.incomplete_details, Some(json!({"reason": "max_tokens"})));
    assert_eq!(reply.refusal, Some(json!({"type": "refusal"})));
    assert_eq!(reply.status, "incomplete");
    assert_eq!(reply.usage["input_tokens"], 3);
    // The conversion feeds the same wire object the digest reads, so `stop_reason` reaches `cleanup`.
    assert_eq!(reply.response(Api::Responses)["stop_reason"], "max_tokens");
}

// 5. `duration_s` rounds like Python's `round(x, 1)`: ties to even, and no error introduced by `x * 10`.
#[test]
fn round1_matches_python_bankers_rounding() {
    for (input, expected) in [
        (2.25, 2.2),
        (2.35, 2.4),
        (0.15, 0.1),
        (2.55, 2.5),
        (2.45, 2.5),
        (1.0, 1.0),
        (1.26, 1.3),
    ] {
        assert_eq!(round1(input), expected, "round1({input})");
    }
}

/// A failure in the shape `ModelClient` reports it, for the recovery-predicate tests below.
fn failure(status: u16, body: &str, code: Option<&str>) -> ModelFailure {
    ModelFailure {
        message: format!("HTTP {status}: {body}"),
        status,
        body: body.to_string(),
        code: code.map(str::to_string),
        layer: if status == 200 { "stream" } else { "request" }.to_string(),
        retry_after: None,
        retried_s: 0.0,
    }
}

// 6. R-10: `rejects_transcript_edit()` (`agent.ModelError.rejects_transcript_edit`), one assertion per tier.
#[test]
fn a_400_always_rejects_the_edit_whatever_it_says() {
    for body in [
        "{\"error\":{\"message\":\"No matching tool call\"}}",
        "not json at all",
        "",
    ] {
        assert!(failure(400, body, None).rejects_transcript_edit(), "{body}");
    }
}

#[test]
fn a_422_rejects_only_with_both_a_content_path_and_a_schema_error() {
    let both = r#"{"error":{"message":"Invalid body for input[0].content: invalid type: string, expected array"}}"#;
    assert!(failure(422, both, Some("invalid_request_error")).rejects_transcript_edit());

    // The dotted form, the message path without `.content`, and every schema wording count.
    for (body, wording) in [
        (
            r#"{"error":{"message":"messages[2].content: missing field `text`"}}"#,
            "missing field",
        ),
        (
            r#"{"error":{"message":"input.1.content: unknown variant `image`"}}"#,
            "unknown variant",
        ),
        (
            r#"{"error":{"message":"messages[0].content: unknown field `foo`"}}"#,
            "unknown field",
        ),
        (
            r#"{"error":{"message":"input.3.content: invalid type"}}"#,
            "invalid type",
        ),
        (
            r#"{"error":{"message":"input[0]: invalid type: string, expected array"}}"#,
            "input[0]",
        ),
    ] {
        assert!(failure(422, body, None).rejects_transcript_edit(), "{wording}");
    }

    // A path without a schema error names no fault this transcript edit could have caused.
    assert!(!failure(
        422,
        r#"{"error":{"message":"input[0].content is not accepted by this model"}}"#,
        None
    )
    .rejects_transcript_edit());
    // A schema error without a content path can be a tool definition or a model setting.
    assert!(!failure(422, r#"{"error":{"message":"tools[0]: missing field `name`"}}"#, None).rejects_transcript_edit());
    // The regexes read the unwrapped message, but a body that names neither is still a no.
    assert!(!failure(422, r#"{"error":{"message":"invalid model"}}"#, None).rejects_transcript_edit());
}

#[test]
fn a_200_stream_rejection_needs_the_validation_code_and_the_unpaired_wording() {
    let unpaired = r#"{"error":{"message":"No tool call found for function call output with call_id call_1"}}"#;
    assert!(failure(200, unpaired, Some("validation_error")).rejects_transcript_edit());
    assert!(failure(200, unpaired, Some("invalid_request_error")).rejects_transcript_edit());

    // The four upstream `UNPAIRED` sentences count too, in any case.
    let regex_wording = r#"{"error":{"message":"messages: `tool_use` ids were found without `tool_result` blocks"}}"#;
    assert!(failure(200, regex_wording, Some("validation_error")).rejects_transcript_edit());
    let upper = r#"{"error":{"message":"NO TOOL CALL FOUND FOR FUNCTION CALL OUTPUT"}}"#;
    assert!(failure(200, upper, Some("validation_error")).rejects_transcript_edit());

    // The code is a gate: a gateway's capacity error that happens to quote the wording is still not an edit.
    assert!(!failure(200, unpaired, Some("server_error")).rejects_transcript_edit());
    assert!(!failure(200, unpaired, None).rejects_transcript_edit());
    // …and the wording is a gate too.
    assert!(!failure(
        200,
        r#"{"error":{"message":"the stream was closed early"}}"#,
        Some("validation_error")
    )
    .rejects_transcript_edit());
    // A non-200 status never takes the stream branch.
    assert!(!failure(429, unpaired, Some("validation_error")).rejects_transcript_edit());
    assert!(!failure(500, unpaired, Some("validation_error")).rejects_transcript_edit());
}

// 7. R-11: `image_input_error()` (`agent.image_input_error`) is verbatim, and only a 200 takes that branch.
#[test]
fn image_validation_text_is_recognised_inside_a_200_stream() {
    for body in [
        "input_image image_url normalization error",
        "invalid_image",
        "invalid_image_data",
        "the image is an invalid image",
        "image data failed to decode",
        "image data is invalid",
        "IMAGE DATA IS INVALID",
    ] {
        assert!(image_input_error(body), "{body}");
    }
    for body in [
        "rate limit exceeded",
        "invalid request",
        "image attached",
        "no tool output",
    ] {
        assert!(!image_input_error(body), "{body}");
    }

    // The status decides which rule applies: the 200 rule is the regex, the 400/422 rule is "says image".
    assert!(image_rejected(&failure(400, "the image is too large", None)));
    assert!(image_rejected(&failure(422, "vision is not supported", None)));
    assert!(image_rejected(&failure(422, "multimodal input rejected", None)));
    assert!(image_rejected(&failure(
        200,
        "invalid_image_data",
        Some("server_error")
    )));
    assert!(!image_rejected(&failure(400, "bad tool arguments", None)));
    assert!(!image_rejected(&failure(200, "rate limit", None)));
    // `\b` in the source: a longer word that merely contains "image" is not an image complaint.
    assert!(!image_rejected(&failure(
        400,
        "the file was reimaged by the tool",
        None
    )));
    assert!(!image_rejected(&failure(
        422,
        "multimodality is a research topic",
        None
    )));
    assert!(!image_rejected(&failure(400, "a visionary plan", None)));
}

// 7b. A local refusal is already final after the transport's three attempts.
#[test]
fn a_local_refusal_is_not_retried_at_the_call_layer() {
    let body = "nothing is listening at 127.0.0.1:4000 (the connection was refused). That address is on this machine: start the server there.";
    let marked = failure(0, body, Some(freehand_providers::transport::LOCAL_REFUSED_CODE));
    assert!(!retryable(&marked, Layer::Connection, None));
    // The marker decides, not the wording: the same sentence without it still follows the connection budget.
    let unmarked = failure(0, body, None);
    assert!(retryable(&unmarked, Layer::Connection, None));
}

// 8. R-10: the provider's `ModelError` keeps its code and is classified into the right retry layer.
#[test]
fn a_provider_failure_keeps_its_code_and_layer() {
    let error =
        freehand_providers::error::ModelError::new(422, r#"{"error":{"message":"input[0].content: invalid type"}}"#);
    let failure = ModelFailure::from_model_error(error);
    assert_eq!(failure.status, 422);
    assert_eq!(failure.code, None, "this body names no code");
    assert_eq!(failure.layer, "request");
    assert_eq!(
        failure.message,
        r#"HTTP 422: {"error":{"message":"input[0].content: invalid type"}}"#
    );

    let with_code = freehand_providers::error::ModelError::new(
        400,
        r#"{"error":{"code":"invalid_request_error","message":"bad"}}"#,
    );
    assert_eq!(
        ModelFailure::from_model_error(with_code).code.as_deref(),
        Some("invalid_request_error")
    );

    // A transport failure is the connection layer and has no status prefix.
    let transport = ModelFailure::from_model_error(freehand_providers::error::ModelError::new(0, "refused"));
    assert_eq!(transport.layer, "connection");
    assert_eq!(transport.message, "refused");
}

#[test]
fn a_stream_failure_carries_its_code_instead_of_having_it_recovered_from_the_rendering() {
    // `freehand_providers` renders `StreamFailure` as `"{code}: {body}"` (`providers.StreamFailure`), so the JSON
    // `ModelError.code` cannot be read from the message. The stream variant carries the code itself; the legacy
    // `new(200, …)` constructor does not guess it out of the message any more.
    let rendered = r#"validation_error: {"error":{"message":"No tool call found for function call output"}}"#;
    let error = freehand_providers::error::ModelError::stream(
        Some("validation_error".to_string()),
        rendered,
        r#"{"error":{"message":"No tool call found for function call output"}}"#,
    );
    let failure = ModelFailure::from_model_error(error);
    assert_eq!(failure.status, 200);
    assert_eq!(failure.code.as_deref(), Some("validation_error"));
    assert_eq!(failure.layer, "stream");
    assert!(
        failure.rejects_transcript_edit(),
        "the code must reach the 200 branch: {failure:?}"
    );

    // The legacy constructor keeps the classifier but never invents a code from prose.
    let guessed = ModelFailure::from_model_error(freehand_providers::error::ModelError::new(200, rendered));
    assert_eq!(guessed.code, None);
    assert_eq!(guessed.layer, "stream");
}

/// The recovery table is data: this is the L3 contract for `agent.Agent.interrupted`. The order is the policy, so
/// each case asserts the whole candidate list, not just its first element.
#[test]
fn the_recovery_table_keeps_upstream_s_branch_order() {
    let none = RecoveryInputs {
        edited_pending: false,
        last_good_exists: false,
        overflow_compacted: false,
        rollback: false,
    };

    // `agent.Agent.interrupted`: an effort validation error is final, before anything may rewrite the transcript.
    let effort = failure(400, r#"{"error":{"message":"reasoning_effort: invalid value"}}"#, None);
    assert_eq!(
        classify_recovery(&effort, none),
        vec![Recovery::EffortInvalid, Recovery::Report]
    );

    // `agent.Agent.interrupted`: one forced compaction, then `context_full` once it already ran.
    let overflow = failure(400, "the context length has been exceeded", None);
    assert_eq!(
        classify_recovery(&overflow, none),
        vec![Recovery::OverflowCompaction, Recovery::ContextLength, Recovery::Report]
    );
    let again = RecoveryInputs {
        overflow_compacted: true,
        ..none
    };
    assert_eq!(
        classify_recovery(&overflow, again),
        vec![Recovery::OverflowExhausted, Recovery::ContextLength, Recovery::Report]
    );

    // `agent.Agent.run_turn`: a roll back needs an edited transcript, a rejection of it, and a last good copy.
    let edited = failure(400, r#"{"error":{"message":"bad"}}"#, None);
    assert_eq!(
        classify_recovery(
            &edited,
            RecoveryInputs {
                edited_pending: true,
                last_good_exists: true,
                overflow_compacted: false,
                rollback: false,
            }
        ),
        vec![Recovery::RollBack, Recovery::Report]
    );
    // …and without the last good copy it is a plain failure.
    assert_eq!(
        classify_recovery(
            &edited,
            RecoveryInputs {
                edited_pending: true,
                last_good_exists: false,
                overflow_compacted: false,
                rollback: false,
            }
        ),
        vec![Recovery::Report]
    );

    // `agent.Agent.run_turn`: calls without results, *before* the image branch.
    let unpaired = failure(
        400,
        r#"{"error":{"message":"No tool output found for function call with call_id x"}}"#,
        None,
    );
    assert_eq!(
        classify_recovery(&unpaired, none),
        vec![Recovery::PairMissingCalls, Recovery::Report]
    );

    // `agent.Agent.run_turn`: a rejected image, only when the body says so; a 200 stream failure counts too.
    let image = failure(400, r#"{"error":{"message":"Could not process image"}}"#, None);
    assert_eq!(
        classify_recovery(&image, none),
        vec![Recovery::StripImages, Recovery::Report]
    );
    assert_eq!(
        classify_recovery(&image, RecoveryInputs { ..none }),
        vec![Recovery::StripImages, Recovery::Report]
    );

    // `agent.Agent.run_turn`: reasoning items, after images.
    let reasoning = failure(
        400,
        r#"{"error":{"message":"thinking block signature is invalid"}}"#,
        None,
    );
    assert_eq!(
        classify_recovery(&reasoning, none),
        vec![Recovery::StripReasoning, Recovery::Report]
    );

    // A compaction the service rejected is restored after every repair branch and before the terminal states.
    let rejected_compaction = failure(400, r#"{"error":{"message":"bad"}}"#, None);
    let with_rollback = RecoveryInputs { rollback: true, ..none };
    assert_eq!(
        classify_recovery(&rejected_compaction, with_rollback),
        vec![Recovery::RevertCompaction, Recovery::Report]
    );

    // `agent.Agent.run_turn`: the usage limit is terminal and comes before the context-length branch.
    let usage = failure(
        429,
        r#"{"error":{"code":"usage_limit_reached"}}"#,
        Some(freehand_providers::retry::USAGE_LIMIT_CODE),
    );
    assert_eq!(
        classify_recovery(&usage, none),
        vec![Recovery::UsageLimit, Recovery::Report]
    );

    // `agent.Agent.run_turn`: an explicit context-length code is `context_full` even with no overflow wording.
    let explicit = failure(
        400,
        r#"{"error":{"code":"context_length_exceeded"}}"#,
        Some("context_length_exceeded"),
    );
    assert_eq!(
        classify_recovery(&explicit, none),
        vec![Recovery::OverflowCompaction, Recovery::ContextLength, Recovery::Report]
    );

    // Nothing recognised: report.
    assert_eq!(
        classify_recovery(&failure(500, "boom", None), none),
        vec![Recovery::Report]
    );
}

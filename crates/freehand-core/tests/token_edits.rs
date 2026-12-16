//! Upstream `test_runtime.py` transcript-edit estimates, at the pure-token layer.
//!
//! `text_size`/`estimate_tokens`/`viewed_images` are the functions the agent uses after adopting an edited
//! transcript; these tests pin the three behaviours the Python suite calls out.

use freehand_core::tokens::{estimate_tokens, text_size, viewed_images, IMAGE_TOKENS_EST};
use serde_json::json;

#[test]
fn test_the_context_estimate_after_an_edit_counts_images_not_their_bytes() {
    let text = json!([{"type":"message","role":"user","content":[{"type":"input_text","text":"x".repeat(4000)}]}]);
    let image = json!({"type":"message","role":"user","content":[
        {"type":"input_image","image_url": format!("data:image/png;base64,{}", "A".repeat(1_000_000))}
    ]});
    let mut items = text.as_array().unwrap().clone();
    items.push(image);
    let with_image = serde_json::Value::Array(items);
    let (chars, images) = text_size(&with_image);
    assert_eq!(images, 1);
    assert!(chars < 5000, "the base64 payload was counted: {chars}");

    let (estimate, before_images, after_images) = estimate_tokens(10_000, &text, &with_image);
    assert_eq!((before_images, after_images), (0, 1));
    let estimate = estimate.unwrap();
    assert!((estimate - (10_000 + IMAGE_TOKENS_EST)).abs() <= 750, "{estimate}");

    let (back, _, _) = estimate_tokens(10_000 + IMAGE_TOKENS_EST, &with_image, &text);
    assert!((back.unwrap() - 10_000).abs() <= 750, "{back:?}");
}

#[test]
fn test_a_second_edit_before_the_next_request_starts_from_the_first_edits_estimate() {
    let text = json!([{"type":"message","role":"user","content":[{"type":"input_text","text":"x".repeat(4000)}]}]);
    let image = json!({"type":"message","role":"user","content":[
        {"type":"input_image","image_url": format!("data:image/png;base64,{}", "A".repeat(200_000))}
    ]});
    let mut first = text.as_array().unwrap().clone();
    first.push(image.clone());
    first.push(image);
    let first = serde_json::Value::Array(first);
    let (first_est, before, after) = estimate_tokens(10_000, &text, &first);
    assert_eq!((before, after), (0, 2));
    let first_est = first_est.unwrap();
    assert!(
        (first_est - (10_000 + 2 * IMAGE_TOKENS_EST)).abs() <= 1500,
        "{first_est}"
    );

    let (second, before, after) = estimate_tokens(first_est, &first, &text);
    assert_eq!((before, after), (2, 0));
    assert!((second.unwrap() - 10_000).abs() <= 1500, "{second:?}");
}

#[test]
fn test_an_edit_counts_as_viewing_images_only_when_it_adds_images_and_nothing_else() {
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let before = json!([
        {"role":"user","content":"look at my screenshots"},
        {"role":"assistant","content":[{"type":"text","text":"ok"}]},
        {"role":"user","content":[{"type":"text","text":"earlier"}]}
    ]);
    let added = json!([
        {"role":"user","content":[
            {"type":"text","text":"look at my screenshots"},
            {"type":"text","text":"[screenshots attached]"},
            {"type":"image","source":{"type":"base64","media_type":"image/png","data":png}},
            {"type":"image","source":{"type":"base64","media_type":"image/png","data":png}}
        ]},
        {"role":"assistant","content":[{"type":"text","text":"ok"}]},
        {"role":"user","content":[{"type":"text","text":"earlier"}]}
    ]);
    assert_eq!(viewed_images(&before, &added).map(|images| images.len()), Some(2));

    let mut rewritten = added.as_array().unwrap().clone();
    rewritten[0] = json!({"role":"user","content":"rewritten"});
    assert!(viewed_images(&before, &serde_json::Value::Array(rewritten)).is_none());

    let mut dropped = before.as_array().unwrap().to_vec();
    dropped.push(added.as_array().unwrap().last().unwrap().clone());
    assert!(viewed_images(&before, &serde_json::Value::Array(dropped)).is_none());
}

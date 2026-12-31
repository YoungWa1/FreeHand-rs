use super::*;

use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("freehand-updates-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn settings(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

#[test]
fn a_release_version_is_numbers_and_trailing_zeros_do_not_count() {
    assert_eq!(version("0.2.0"), Some(vec![0, 2]));
    assert_eq!(version("1.2.3"), Some(vec![1, 2, 3]));
    assert_eq!(version("0.2.0.0"), Some(vec![0, 2]));
    assert_eq!(version("0.2"), Some(vec![0, 2]));
    // Anything that is not a final release is neither compared nor shown.
    assert_eq!(version("0.2.0b1"), None);
    assert_eq!(version("0.2.0-rc1"), None);
    assert_eq!(version("1"), None, "a single number is not a release");
    assert_eq!(version(""), None);
    assert_eq!(version(" 0.2.0"), None);
    assert_eq!(version("0..2"), None);
    assert_eq!(version(&format!("1.{}", "0".repeat(MAX_VERSION_LENGTH))), None);
}

#[test]
fn a_newer_release_is_reported_once_and_only_when_it_is_newer() {
    let home = scratch("newer");
    write_state(&home, &settings(serde_json::json!({"latest": "0.3.0"})));
    assert_eq!(newer(&home, "0.2.0").as_deref(), Some("0.3.0"));
    // The same release, or an older one, says nothing.
    assert_eq!(newer(&home, "0.3.0"), None);
    assert_eq!(newer(&home, "0.4.0"), None);
    // A `latest` that is not a release is dropped rather than compared.
    write_state(&home, &settings(serde_json::json!({"latest": "0.3.0b1"})));
    assert_eq!(newer(&home, "0.2.0"), None);
    // No state file at all is "nothing known".
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn the_notice_names_freehand_update_and_honours_both_switches() {
    let home = scratch("notice");
    write_state(&home, &settings(serde_json::json!({"latest": "0.3.0"})));
    let none = Map::new();
    assert_eq!(
        notice_with(&none, &home, "0.2.0", false, true).as_deref(),
        Some("Freehand 0.3.0 is available: freehand update")
    );
    // `"update_check": false` in config.json turns it off.
    let off = settings(serde_json::json!({"update_check": false}));
    assert_eq!(notice_with(&off, &home, "0.2.0", false, true), None);
    // ... and so does FREEHAND_NO_UPDATE_CHECK.
    assert_eq!(notice_with(&none, &home, "0.2.0", true, true), None);
    // A source checkout has no upgrade to offer, so it says nothing either.
    assert_eq!(notice_with(&none, &home, "0.2.0", false, false), None);
    // An explicit `true` is not `false`: the check stays on.
    let on = settings(serde_json::json!({"update_check": true}));
    assert!(notice_with(&on, &home, "0.2.0", false, true).is_some());
    // Nothing newer: no line, whatever the switches say.
    assert_eq!(notice_with(&none, &home, "0.3.0", false, true), None);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn the_index_answer_is_read_from_its_info_block() {
    assert_eq!(
        latest_from_index(r#"{"info":{"version":"0.3.0"},"releases":{}}"#).as_deref(),
        Some("0.3.0")
    );
    assert_eq!(latest_from_index(r#"{"info":{"version":"0.3.0b1"}}"#), None);
    assert_eq!(latest_from_index(r#"{"info":{}}"#), None);
    assert_eq!(latest_from_index("not json"), None);
}

#[test]
fn a_check_is_owed_once_a_day() {
    let home = scratch("daily");
    let none = Map::new();
    // Nothing recorded yet: today's check is owed.
    assert!(due(&none, &home, false, true));
    // The claim takes it, and a second claim the same day gets nothing.
    assert!(claim_check(&home));
    assert!(!claim_check(&home));
    assert!(!due(&none, &home, false, true), "already checked today");
    // A stamp from yesterday is due again.
    write_state(&home, &settings(serde_json::json!({"checked": now() - DAY_S - 1.0})));
    assert!(due(&none, &home, false, true));
    // A stamp from the future is not a check of today: it is ignored rather than believed forever.
    write_state(&home, &settings(serde_json::json!({"checked": now() + 10_000.0})));
    assert!(due(&none, &home, false, true));
    // The switches apply before the clock is even read.
    assert!(!due(&none, &home, true, true));
    assert!(!due(&none, &home, false, false));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_finished_check_keeps_the_stamp_and_records_the_latest_release() {
    let home = scratch("run");
    let mut asked = 0;
    let finished = run_check(&home, |url| {
        asked += 1;
        assert_eq!(url, INDEX);
        // The index answers a release this build can compare.
        Some("0.3.1".to_string())
    });
    assert!(finished);
    assert_eq!(asked, 1);
    let recorded = state(&home);
    assert_eq!(
        recorded.get("latest").and_then(Value::as_str),
        Some("0.3.1"),
        "the release the index named"
    );
    assert!(
        recorded.get("checked").and_then(Value::as_f64).is_some(),
        "and the stamp of the check that found it"
    );
    // A second run the same day asks the index nothing (the claim was already taken).
    let mut asked_again = 0;
    assert!(!run_check(&home, |_| {
        asked_again += 1;
        Some("0.9.0".to_string())
    }));
    assert_eq!(asked_again, 0, "the daily claim is what stops the second request");
    let _ = std::fs::remove_dir_all(&home);
}

/// Regression: the Rust build updates through its own native path, so the daily check must never hand it to the
/// upstream pip/uv installers even when a newer PyPI release is found and the settings allow automatic updates.
#[test]
fn a_native_build_never_starts_a_pip_or_managed_install_after_a_check() {
    assert!(
        crate::update::is_native_build(),
        "the test binary is built from the workspace checkout, so it is a native build"
    );
    assert_eq!(
        auto_update_target(
            "999.0.0",
            freehand_core::PRODUCT_VERSION,
            true,
            true,
            true,
            crate::update::is_native_build()
        ),
        None
    );
    let mut managed_started: Vec<String> = Vec::new();
    let mut pip_started: Vec<String> = Vec::new();
    after_check_with(
        "999.0.0",
        crate::update::is_native_build(),
        |version| managed_started.push(version.to_string()),
        |version| pip_started.push(version.to_string()),
    );
    assert!(
        managed_started.is_empty() && pip_started.is_empty(),
        "native build started {managed_started:?} / {pip_started:?}"
    );
    // The Python package layout (non-native) is still offered when the settings allow it.
    assert_eq!(
        auto_update_target("999.0.0", "0.2.1", true, true, false, false),
        Some("managed")
    );
    assert_eq!(
        auto_update_target("999.0.0", "0.2.1", false, true, true, false),
        Some("pip")
    );
}

#[test]
fn a_failed_or_odd_check_leaves_the_latest_release_alone() {
    let home = scratch("fail");
    write_state(&home, &settings(serde_json::json!({"latest": "0.3.0"})));
    assert!(!run_check(&home, |_| None), "offline: nothing recorded");
    assert_eq!(
        state(&home).get("latest").and_then(Value::as_str),
        Some("0.3.0"),
        "the last release it did see stays"
    );
    // A day later the index answers something that is not a release: it is dropped, not shown.
    write_state(
        &home,
        &settings(serde_json::json!({"checked": now() - DAY_S - 1.0, "latest": "0.3.0"})),
    );
    assert!(!run_check(&home, |_| Some("not-a-version".to_string())));
    assert_eq!(state(&home).get("latest").and_then(Value::as_str), Some("0.3.0"));
    // ... and the stamp moved on, so it does not ask again today.
    assert!(!due(&Map::new(), &home, false, true));
    let _ = std::fs::remove_dir_all(&home);
}

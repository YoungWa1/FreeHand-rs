use super::*;
use freehand_routing::config::{Approval, Extras, Route, RouterState};

fn home(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fh-extras-report-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn route(name: &str, env: &str) -> Route {
    Route {
        name: name.into(),
        provider: "openai-chat".into(),
        api_base: "http://127.0.0.1:9/v1".into(),
        api_key_env: env.into(),
        model: "m".into(),
        priority: 1,
        daily_budget: Some(5),
        cooldown_s: 0,
    }
}

#[test]
fn status_json_reports_the_product_version() {
    let home = home("status-version");
    let status = status_json(&home);
    // The product version (`APP_VERSION`), the same one `--version` and the desktop shell print. It is the port's
    // own build number over the upstream track (`PRODUCT_VERSION`, 0.2.0): a release extends the upstream version
    // with a dot (`0.2.0.6`), so it is reported as-is and never equals the upstream version itself.
    assert_eq!(status["version"], freehand_core::APP_VERSION);
    let app = status["version"].as_str().unwrap();
    assert!(
        freehand_core::APP_VERSION == freehand_core::PRODUCT_VERSION
            || app.starts_with(&format!("{}.", freehand_core::PRODUCT_VERSION)),
        "APP_VERSION {app} extends PRODUCT_VERSION {}",
        freehand_core::PRODUCT_VERSION
    );
}

#[test]
fn doctor_passes_when_keys_are_saved_and_fails_when_they_are_missing() {
    let home = home("doctor");
    let extras = Extras {
        setup_version: 1,
        default_route: Some("gw".into()),
        routes: vec![route("gw", "FH_EXTRAS_TEST_MISSING_KEY")],
        approval: Approval::default(),
    };
    config::save(&home, &extras).unwrap();
    let mut out = Vec::new();
    assert!(!doctor(&home, &mut out), "a missing key is reported");
    assert!(String::from_utf8(out).unwrap().contains("缺失"));
    std::fs::write(
        home.join("auth.json"),
        r#"{"active":null,"accounts":{},"api_keys":{"FH_EXTRAS_TEST_MISSING_KEY":"k"}}"#,
    )
    .unwrap();
    let mut out = Vec::new();
    assert!(doctor(&home, &mut out));
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("全部就绪") && text.contains("已就绪"), "{text}");
}

#[test]
fn doctor_names_the_core_version_separately_from_the_build_version() {
    let home = home("doctor-version");
    config::save(&home, &Extras::default()).unwrap();
    let mut out = Vec::new();
    doctor(&home, &mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains(&format!("内嵌 FreeHand {}", freehand_core::PRODUCT_VERSION)),
        "doctor must show the embedded core version: {text}"
    );
    assert!(
        text.contains(&format!("freehand-rs {}", freehand_core::APP_VERSION)),
        "doctor must show the build version separately: {text}"
    );
}

#[test]
fn doctor_reports_a_broken_auth_json_without_panicking() {
    let home = home("broken-auth");
    std::fs::write(home.join("auth.json"), "{not json").unwrap();
    config::save(&home, &Extras::default()).unwrap();
    let mut out = Vec::new();
    assert!(!doctor(&home, &mut out));
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("not valid JSON"), "{text}");
}

#[test]
fn doctor_validates_config_json_and_reports_021_settings_without_echoing_context() {
    let home = home("config");
    config::save(
        &home,
        &Extras {
            routes: vec![route("local", "")],
            ..Extras::default()
        },
    )
    .unwrap();
    std::fs::write(
        home.join("config.json"),
        r#"{"request_user_input":false,"auto_update":false,"update_check":true,"custom_context":"private instructions"}"#,
    )
    .unwrap();
    let mut out = Vec::new();
    assert!(doctor(&home, &mut out));
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("request_user_input=false"), "{text}");
    assert!(text.contains("auto_update=false"), "{text}");
    assert!(text.contains("custom_context=已设置"), "{text}");
    assert!(
        !text.contains("private instructions"),
        "custom_context must not be echoed: {text}"
    );

    std::fs::write(home.join("config.json"), "{not json").unwrap();
    let mut out = Vec::new();
    assert!(!doctor(&home, &mut out));
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains("config.json") && text.contains("not valid JSON"),
        "{text}"
    );
}

#[test]
fn report_aggregates_counters_and_budget() {
    let home = home("report");
    let r = route("gw", "");
    config::save(
        &home,
        &Extras {
            routes: vec![r.clone()],
            ..Extras::default()
        },
    )
    .unwrap();
    let mut state = RouterState::default();
    state.record(&r, true, 1000);
    state.record(&r, true, 1000);
    state.record(&r, false, 1000);
    config::save_state(&home, &state);
    let mut out = Vec::new();
    report(&home, &mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("成功 2 / 失败 1（67%）"), "{text}");
    assert!(text.contains("日预算 5"), "{text}");
}

#[test]
fn route_list_marks_the_default_and_mentions_setup_when_empty() {
    let home = home("routes");
    let mut out = Vec::new();
    list_routes(&home, &mut out);
    assert!(String::from_utf8(out).unwrap().contains("--setup"));
    config::save(
        &home,
        &Extras {
            default_route: Some("gw".into()),
            routes: vec![route("gw", "UNSET_KEY")],
            ..Extras::default()
        },
    )
    .unwrap();
    let mut out = Vec::new();
    list_routes(&home, &mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("* gw"), "{text}");
    assert_eq!(config::load(&home).unwrap().routes.len(), 1);
}

#[test]
fn sessions_summary_aggregates_meta_and_reports_missing_meta() {
    let home = home("sessions");
    let a = home.join("sessions").join("a").join(".state");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(
            a.join("meta.json"),
            r#"{"status":"done","model_calls":3,"tool_calls":2,"input_tokens":1000,"cached_tokens":400,"cache_write_tokens":50,"output_tokens":200,"cost_usd":0.125}"#,
        )
        .unwrap();
    let b = home.join("sessions").join("b").join(".state");
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(
        b.join("meta.json"),
        r#"{"status":"error","model_calls":1,"input_tokens":500,"cached_tokens":100,"cost_usd":0.025}"#,
    )
    .unwrap();
    std::fs::create_dir_all(home.join("sessions").join("c")).unwrap();
    let mut out = Vec::new();
    sessions_summary(&home, &mut out);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("3 个会话，2 个有 meta"), "{text}");
    assert!(text.contains("模型调用 4"), "{text}");
    assert!(text.contains("工具调用 2"), "{text}");
    assert!(text.contains("输入 1500 tokens（缓存命中 33%，写入 50）"), "{text}");
    assert!(text.contains("输出 200 tokens · 成本 $0.1500"), "{text}");
    assert!(text.contains("done=1 error=1"), "{text}");
}

#[test]
fn sessions_summary_handles_an_empty_or_missing_home() {
    let home = home("nosessions");
    let mut out = Vec::new();
    sessions_summary(&home, &mut out);
    assert!(String::from_utf8(out).unwrap().contains("还没有 sessions 目录"));
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    let mut out = Vec::new();
    sessions_summary(&home, &mut out);
    assert!(String::from_utf8(out).unwrap().contains("还没有会话"));
}

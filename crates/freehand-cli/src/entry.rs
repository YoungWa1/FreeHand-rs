//! CLI entry helpers shared by the interactive branches: the override map and the answer when this build has no
//! `tui` feature. Kept out of `lib.rs`/`headless.rs` so neither crosses its file-length budget.

/// The five `--model/--effort/--provider/--api-base/--api-key-env` values as `config.json` spells them, keeping only
/// the ones actually given (`cli.main`: `if v`, so `--api-base ""` is dropped).
pub(crate) fn interactive_overrides(cli: &crate::Cli) -> serde_json::Map<String, serde_json::Value> {
    let mut overrides = serde_json::Map::new();
    let mut put = |key: &str, value: &Option<String>| {
        if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
            overrides.insert(key.to_string(), serde_json::Value::String(value.clone()));
        }
    };
    put("model", &cli.model);
    put("reasoning_effort", &cli.effort);
    put("provider", &cli.provider);
    put("api_base", &cli.api_base);
    put("api_key_env", &cli.api_key_env);
    overrides
}

/// The interactive entry when this build has no `tui` feature: the same message and exit code as the no-console
/// branch, so a scripted caller still gets a clear answer.
#[cfg(not(feature = "tui"))]
pub(crate) fn no_tui_entry(overrides: serde_json::Map<String, serde_json::Value>) -> Result<i32, String> {
    let _ = overrides;
    eprintln!(
        "this build of freehand has no terminal interface (built without the `tui` feature); use -p TASK or --json"
    );
    Ok(1)
}

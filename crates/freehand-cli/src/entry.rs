//! CLI entry helpers shared by the interactive branches: the override map and the answer when this build has no
//! `tui` feature. Kept out of `lib.rs`/`headless.rs` so neither crosses its file-length budget.

/// The five `--model/--effort/--provider/--api-base/--api-key-env` values as `config.json` spells them, keeping only
/// the ones actually given (`cli.main`: `if v`, so `--api-base ""` is dropped).
use freehand_core::keys as k;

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

/// 子命令在未编入对应 feature 时的回答（退出码 1，并在 stderr 说明需要的 feature）。
#[cfg(any(not(feature = "workbench"), not(feature = "server"), not(feature = "control")))]
fn missing(command: &str, feature: &str) -> Result<i32, String> {
    eprintln!("the `{command}` command was not built into this binary (requires the `{feature}` feature)");
    Ok(1)
}

/// `skills` 子命令（需要 `workbench`）。
pub(crate) fn skills_run() -> Result<i32, String> {
    #[cfg(feature = "workbench")]
    {
        crate::skills::run()
    }
    #[cfg(not(feature = "workbench"))]
    missing("skills", "workbench")
}

/// `mcp` 子命令（需要 `workbench`）。
pub(crate) fn mcp_run(action: crate::McpAction) -> Result<i32, String> {
    #[cfg(feature = "workbench")]
    {
        crate::mcp::run(action)
    }
    #[cfg(not(feature = "workbench"))]
    {
        let _ = action;
        missing("mcp", "workbench")
    }
}

/// `web` 子命令（需要 `server`）。
pub(crate) async fn web_run(
    port: u16,
    no_open: bool,
    background: bool,
    daemon: bool,
    json: bool,
    stop: bool,
) -> Result<i32, String> {
    #[cfg(feature = "server")]
    {
        crate::web::run(port, no_open, background, daemon, json, stop).await
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = (port, no_open, background, daemon, json, stop);
        missing("web", "server")
    }
}

/// 隐藏的 `--serve` 子进程入口（需要 `server`）。
pub(crate) async fn web_serve_child() -> Result<i32, String> {
    #[cfg(feature = "server")]
    {
        crate::web::serve_child().await
    }
    #[cfg(not(feature = "server"))]
    missing("web --serve", "server")
}

/// `acp` 子命令（需要 `control`）。
pub(crate) fn acp_run() -> Result<i32, String> {
    #[cfg(feature = "control")]
    {
        match std::thread::spawn(|| crate::acp::run(serde_json::Map::new())).join() {
            Ok(result) => result,
            Err(_) => Err("the ACP server thread panicked".to_string()),
        }
    }
    #[cfg(not(feature = "control"))]
    missing("acp", "control")
}

/// `mcp.servers` (`mcp.py`): the names of the configured entries that say how to start, in file order — the same
/// filter as `cli::mcp::servers`, kept here so a build without the `workbench` feature still renders the context
/// block's MCP line.
pub(crate) fn mcp_server_names(settings: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    mcp_servers(settings).keys().cloned().collect()
}

/// `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`: the child outlives the app, and a closed console does not signal
/// it. Shared by `web --background` and the MCP client's server spawn.
#[cfg(windows)]
#[allow(dead_code)]
pub(crate) const WINDOWS_DETACHED: u32 = 0x0000_0008 | 0x0000_0200;

/// Clear the inherit flag on this process's standard handles so a detached child does not keep the caller's
/// stdout/stderr pipes open.
#[cfg(windows)]
#[allow(dead_code)]
pub(crate) fn clear_std_handle_inheritance() {
    use std::os::windows::io::AsRawHandle;

    #[link(name = "kernel32")]
    extern "system" {
        fn SetHandleInformation(handle: *mut core::ffi::c_void, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 0x1;
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        if !handle.is_null() {
            // SAFETY: the handle belongs to a live standard stream; the call only changes an inherit flag and its
            // result is deliberately ignored.
            unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// `mcp.servers` (`mcp.py`): the configured `mcp_servers` entries that say how to start (an object whose
/// `command` or `url` is truthy), in file order. Shared by the MCP command, ACP's `mcpServers` list and the
/// headless context block; kept in `entry` so those paths do not depend on the `workbench` feature.
pub(crate) fn mcp_servers(
    settings: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut known = serde_json::Map::new();
    let Some(found) = settings.get(k::MCP_SERVERS).and_then(serde_json::Value::as_object) else {
        return known;
    };
    for (name, spec) in found {
        let Some(object) = spec.as_object() else {
            continue;
        };
        let starts = object.get("command").is_some_and(freehand_core::py::truthy)
            || object.get("url").is_some_and(freehand_core::py::truthy);
        if starts {
            known.insert(name.clone(), spec.clone());
        }
    }
    known
}

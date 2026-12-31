//! `freehand status` (`cli.cmd_status`): the credential lines and exit code.

use super::helpers::{env_set, load_settings, now_secs, py_float, who};
use super::login::plan_line;
use super::*;

/// `freehand status` (`cli.login_key`): every credential Freehand could use, none of them shown.
pub fn status() -> Result<i32, String> {
    status_with(&Store::new())
}

/// [`status`] over an injected store, printing to standard output.
pub fn status_with(store: &Store) -> Result<i32, String> {
    let (lines, code) = status_lines(store).map_err(|err| err.to_string())?;
    let mut out = io::stdout().lock();
    for line in &lines {
        let _ = writeln!(out, "{line}");
    }
    Ok(code)
}

/// The exact lines `status` prints, and its exit code (`0` when a credential was found, else `1`).
pub fn status_lines(store: &Store) -> Result<(Vec<String>, i32), AuthError> {
    let mut lines = Vec::new();
    let account = store.active()?;
    let signed_in = account
        .as_ref()
        .map(|acct| py_truthy(acct.get("refresh_token").unwrap_or(&Value::Null)))
        .unwrap_or(false);
    if let Some(acct) = account.as_ref().filter(|_| signed_in) {
        lines.push(format!("Signed in with ChatGPT as {}", who(acct)));
        if py_truthy(acct.get("plan_usage").unwrap_or(&Value::Null)) {
            lines.push(plan_line());
        } else {
            lines.push(
                "Plan usage is not enabled for this sign-in; run `freehand login` again and allow it.".to_string(),
            );
        }
        let left = py_float(acct.get("expires_at").unwrap_or(&Value::Null)) - now_secs();
        if left > 0.0 {
            lines.push(format!(
                "Access token: valid for {} min (refreshed automatically)",
                (left / 60.0).floor() as i64
            ));
        } else {
            lines.push("Access token: expired (refreshed automatically)".to_string());
        }
    } else {
        lines.push("Not signed in with ChatGPT (`freehand login`).".to_string());
    }

    let saved = store.api_keys();
    let mut names: BTreeSet<String> = KEY_SERVICES.iter().map(|(_, _, var)| var.to_string()).collect();
    names.extend(saved.keys().cloned());
    let mut found: Vec<(String, &'static str)> = Vec::new();
    for name in names {
        if env_set(&name) {
            found.push((name, "environment"));
        } else if saved.contains_key(&name) {
            found.push((name, "saved"));
        }
    }
    for (name, where_) in &found {
        lines.push(format!("API key {name}: {where_}"));
    }
    if found.is_empty() {
        lines
            .push("No API keys (`freehand login openai`, `freehand login anthropic`, or the environment).".to_string());
    }

    // `cli.cmd_status`: the official Copilot runtime. `ready` reads the runtime's cached sign-in under the same home
    // `auth.json` lives in, so the line appears exactly when a request would find a credential there.
    let copilot_ready = crate::copilot::ready(store.root());
    if copilot_ready {
        lines.push("GitHub Copilot: configured (official runtime verifies credentials when used).".to_string());
    }

    let settings = load_settings(store.root());
    let provider = match settings.get(k::PROVIDER) {
        Some(value) if py_truthy(value) => py_str(value),
        _ => freehand_providers::RESPONSES.to_string(),
    };
    let gateway = settings.get(k::GATEWAY).map(py_truthy).unwrap_or(false)
        && settings
            .get("gateway")
            .and_then(|gw| gw.get("api_base"))
            .map(py_truthy)
            .unwrap_or(false);
    lines.push(format!(
        "Provider of new sessions: {provider}{}",
        if gateway {
            " (through the gateway in config.json)"
        } else {
            ""
        }
    ));
    lines.push(format!("Credentials: {}", store.path().display()));

    // `cli.cmd_status`: any credential at all makes `status` succeed.
    Ok((
        lines,
        if signed_in || !found.is_empty() || copilot_ready {
            0
        } else {
            1
        },
    ))
}

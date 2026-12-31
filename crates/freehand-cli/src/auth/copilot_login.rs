//! `login copilot` (`cli.login_copilot`): the official Copilot runtime signs in.

use super::connections::set_default_provider;
use super::*;

/// `login_copilot` (`cli.login_copilot`): the official runtime signs in, printing the device code it hands back and
/// opening the browser unless `--no-browser` was given; without the runtime, upstream's failure sentence and exit 1
/// is what a person sees.
pub(super) fn login_copilot(
    store: &Store,
    args: &LoginArgs,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32, String> {
    let mut invoke = crate::copilot::RealInvoke;
    login_copilot_with(store, args, out, err, &mut invoke)
}

/// [`login_copilot`] with the bridge operation injected, so the device-code notice, the success text and `--default`
/// can be asserted on a machine without a Python interpreter or a GitHub account.
pub(crate) fn login_copilot_with(
    store: &Store,
    args: &LoginArgs,
    out: &mut dyn Write,
    err: &mut dyn Write,
    invoke: &mut dyn crate::copilot::CopilotInvoke,
) -> Result<i32, String> {
    // `cli.login_copilot` (0.1.4): the runtime's keychain is off, so the sign-in would be a file; ask first.
    if !args.allow_plaintext {
        let storage = freehand_session::paths::home().join("copilot-sdk");
        let _ = writeln!(
            out,
            "Freehand runs the official Copilot runtime with its system keychain turned off, so your GitHub sign-in is kept in a file under {} instead of the keychain.",
            storage.display()
        );
        let _ = out.flush();
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            let _ = writeln!(
                err,
                "Copilot sign-in needs your agreement to that: pass --allow-plaintext, or use a supported environment token; see docs/copilot.md."
            );
            return Ok(1);
        }
        let _ = write!(out, "Keep the sign-in in that file? [y/N] ");
        let _ = out.flush();
        let mut answer = String::new();
        let agreed = std::io::stdin().read_line(&mut answer).is_ok()
            && matches!(answer.trim().to_lowercase().as_str(), "y" | "yes");
        if !agreed {
            let _ = writeln!(out, "Nothing was saved.");
            return Ok(1);
        }
    }
    let _ = writeln!(
        out,
        "Starting the official Copilot runtime (first use may download it)."
    );
    let _ = out.flush();
    // `notify` (`cli.login_copilot.notify`): the device code arrives as `{"login": {"url", "code"}}`.
    let no_browser = args.no_browser;
    let result = {
        let mut notify = |message: &Value| {
            let Some(data) = message.get("login").filter(|value| py_truthy(value)) else {
                return;
            };
            let url = data.get("url").map(py_str).unwrap_or_default();
            let code = data.get("code").map(py_str).unwrap_or_default();
            let _ = writeln!(out, "Open {url} and enter code {code}.");
            let _ = out.flush();
            if !no_browser && crate::service::is_openable_url(&url) {
                oauth::open_url(&url);
            }
        };
        let mut data = serde_json::Map::new();
        data.insert("allow_plaintext".to_string(), Value::Bool(true));
        invoke.invoke_data(
            store.root(),
            "login",
            Some(&data),
            Some(&mut notify),
            crate::copilot::LOGIN_TIMEOUT,
        )
    };
    match result {
        Ok(result) => {
            if !py_truthy(result.get("authenticated").unwrap_or(&Value::Null)) {
                let _ = writeln!(err, "GitHub Copilot sign-in was not completed.");
                return Ok(1);
            }
            let login = result
                .get("login")
                .and_then(Value::as_str)
                .filter(|login| !login.is_empty())
                .unwrap_or("your GitHub account");
            let _ = writeln!(out, "Signed in with GitHub Copilot as {login}.");
            let _ = writeln!(
                out,
                "Requests use your Copilot subscription and are subject to its usage limits and billing."
            );
            if args.default {
                let _ = set_default_provider(
                    store.root(),
                    crate::copilot::PROVIDER,
                    &std::collections::BTreeMap::new(),
                )?;
            } else {
                let _ = writeln!(
                    out,
                    "Use `freehand --provider copilot`, or sign in with --default for new sessions."
                );
            }
            Ok(0)
        }
        Err(error) => {
            let _ = writeln!(err, "Copilot sign-in failed: {error}");
            Ok(1)
        }
    }
}

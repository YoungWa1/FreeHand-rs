//! `login` ChatGPT arm (`cli.cmd_login`): the browser PKCE sign-in over real or injected deps.

use super::helpers::who;
use super::login::plan_line;
use super::*;

/// `cmd_login`'s ChatGPT arm (`cli.cmd_login`) over the real browser, HTTPS client, clock and RNG.
///
/// Exit codes are upstream's: 0 signed in, 1 when the sign-in failed or the plan scope was not granted. `--port`,
/// `--new-account` and `--no-browser` are the 0.1.3 flags; they reach the injected `oauth::Deps`.
pub(super) fn login_chatgpt(
    store: &Store,
    args: &LoginArgs,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32, String> {
    let hint = remote_sign_in(args.port);
    let mut deps = oauth::Deps::real();
    deps.port = args.port;
    deps.new_account = args.new_account;
    if args.no_browser || hint.is_some() {
        // `--no-browser`, or a browser that is on another computer: print the link and start nothing.
        deps.open_browser = None;
    }
    login_chatgpt_with(store, &deps, hint.as_deref(), out, err)
}

/// [`login_chatgpt`] with the browser, HTTP and output injected, so the printed contract can be asserted offline.
pub(crate) fn login_chatgpt_with(
    store: &Store,
    deps: &oauth::Deps,
    hint: Option<&str>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<i32, String> {
    if let Some(hint) = hint {
        let _ = writeln!(err, "{hint}");
    }
    let (account, first) = match oauth::login(store, deps) {
        Ok(result) => result,
        Err(error) => {
            let _ = writeln!(err, "Sign-in failed: {error}");
            return Ok(1);
        }
    };
    let _ = writeln!(out, "Signed in with ChatGPT as {}.", who(&account));
    if !py_truthy(account.get("plan_usage").unwrap_or(&Value::Null)) {
        let _ = writeln!(
            out,
            "Plan usage was not granted, so Freehand cannot use your ChatGPT plan with this sign-in. Run \
             `freehand login` again and allow it, or use your own API key (`freehand login openai`)."
        );
        return Ok(1);
    }
    if first {
        // The source string ends with a newline and `print` adds another; the blank line is part of the contract.
        let _ = writeln!(
            out,
            "\nYou're using your ChatGPT plan\nFreehand's requests count toward your ChatGPT plan usage. You can \
             cap Freehand's weekly share or check your usage at {}\n",
            USAGE_URL
        );
    }
    let _ = writeln!(out, "{}", plan_line());
    Ok(0)
}

/// `cli.remote_sign_in`: on a machine whose browser is elsewhere the loopback callback cannot
/// be reached, so upstream prints what to do and does not try to open a browser. `None` on an ordinary install.
fn remote_sign_in(port: u16) -> Option<String> {
    let env_set = |name: &str| std::env::var_os(name).map(|value| !value.is_empty()).unwrap_or(false);
    if env_set("SSH_CONNECTION") || env_set("SSH_TTY") {
        return Some(format!(
            "This is a remote machine: the sign-in ends at 127.0.0.1:{port} here. Forward that port from your own \
             computer first (ssh -L {port}:127.0.0.1:{port} <this host>), then open the link there."
        ));
    }
    if Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists() {
        return Some(format!(
            "This is a container: the sign-in ends at 127.0.0.1:{port} inside it, which your browser cannot \
             reach. Sign in on your own machine instead (see docs/container.md), or publish the port."
        ));
    }
    None
}

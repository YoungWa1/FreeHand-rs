//! `logout` (`cli.cmd_login`): Copilot, API keys, and the ChatGPT revocation.

use super::helpers::{account_mut, active_account};
use super::login::key_target;
use super::*;

/// `freehand logout [service]` (`cli.cmd_login`): copilot, then an API key, then the ChatGPT sign-in, in upstream's
/// order.
pub fn logout(service: Option<&str>, key_env: Option<&str>) -> Result<i32, String> {
    let store = Store::new();
    let name = service.unwrap_or("chatgpt");
    if name == crate::copilot::PROVIDER && key_env.is_none() {
        let mut invoke = crate::copilot::RealInvoke;
        return logout_copilot(&store, &mut io::stdout(), &mut io::stderr(), &mut invoke);
    }
    if key_target(name, key_env).is_some() || name != "chatgpt" {
        return run_logout(&store, service, key_env, &mut io::stdout());
    }
    logout_chatgpt(&store)
}

/// `cmd_logout`'s copilot arm (`cli.cmd_logout`): the SDK runtime really signs out; without it, upstream's failure
/// sentence and exit 1 is the honest answer.
pub(super) fn logout_copilot(
    store: &Store,
    out: &mut dyn Write,
    err: &mut dyn Write,
    invoke: &mut dyn crate::copilot::CopilotInvoke,
) -> Result<i32, String> {
    match invoke.invoke(store.root(), "logout", None, crate::copilot::DEFAULT_TIMEOUT) {
        Ok(result) => {
            let _ = writeln!(
                out,
                "Removed the active Copilot-managed sign-in. Credentials are managed by the official SDK runtime."
            );
            if py_truthy(result.get("authenticated").unwrap_or(&Value::Null)) {
                let _ = writeln!(
                    out,
                    "Another credential source remains active; check COPILOT_GITHUB_TOKEN, GH_TOKEN and gh auth."
                );
            }
            let _ = writeln!(
                out,
                "To revoke authorization, use GitHub Settings > Applications > Authorized OAuth Apps."
            );
            Ok(0)
        }
        Err(error) => {
            let _ = writeln!(err, "Copilot sign-out failed: {error}");
            Ok(1)
        }
    }
}

/// `cmd_logout`'s ChatGPT arm (`cli.cmd_logout`) with the revocation call upstream makes.
fn logout_chatgpt(store: &Store) -> Result<i32, String> {
    logout_chatgpt_with(store, &oauth::REAL_HTTP, &oauth::SYSTEM_CLOCK, &mut io::stdout())
}

/// [`logout_chatgpt`] with the HTTP client, clock and output injected, so the two sentences can be asserted offline.
pub(crate) fn logout_chatgpt_with(
    store: &Store,
    http: &dyn oauth::HttpClient,
    clock: &dyn oauth::Clock,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let signed_in = store
        .active()
        .map_err(|err| err.to_string())?
        .map(|account| py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)))
        .unwrap_or(false);
    if !signed_in {
        let _ = writeln!(out, "Not signed in.");
        return Ok(0);
    }
    let revoked = oauth::logout(store, http, clock).map_err(|err| err.to_string())?;
    if revoked {
        let _ = writeln!(out, "Signed out; the refresh token was revoked.");
    } else {
        let _ = writeln!(
            out,
            "Signed out locally, but revocation could not be confirmed. To be sure, disconnect Freehand in \
             ChatGPT Settings > Security and login > Sign in with ChatGPT."
        );
    }
    Ok(0)
}

/// [`logout`] with the store and the output stream injected.
pub fn run_logout(
    store: &Store,
    service: Option<&str>,
    key_env: Option<&str>,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let service = service.unwrap_or("chatgpt");
    if let Some(target) = key_target(service, key_env) {
        let removed = store.set_api_key(&target.var, None).map_err(|err| err.to_string())?;
        let _ = writeln!(
            out,
            "{}",
            if removed {
                format!("Removed the saved {} API key.", target.label)
            } else {
                format!("No {} API key is saved.", target.label)
            }
        );
        return Ok(0);
    }
    let data = store.load().map_err(|err| err.to_string())?;
    let has_token = active_account(&data)
        .as_ref()
        .map(|acct| py_truthy(acct.get("refresh_token").unwrap_or(&Value::Null)))
        .unwrap_or(false);
    if !has_token {
        let _ = writeln!(out, "Not signed in.");
        return Ok(0);
    }
    // `_clear_tokens` keeps `client_id`, `subject`, `email`, `host_id` and `saved_at`: only these four go
    // (`auth._clear_tokens`), which is what lets a later sign-in reuse the issued client ID.
    let mut data = data;
    if let Some(acct) = account_mut(&mut data) {
        for key in ["access_token", "refresh_token", "id_token", "expires_at"] {
            if let Some(object) = acct.as_object_mut() {
                object.remove(key);
            }
        }
    }
    store.save(&data).map_err(|err| err.to_string())?;
    let _ = writeln!(
        out,
        "Signed out locally, but revocation could not be confirmed. To be sure, disconnect Freehand in ChatGPT \
         Settings > Security and login > Sign in with ChatGPT."
    );
    Ok(0)
}

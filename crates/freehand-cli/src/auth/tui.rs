//! Sign-in and sign-out helpers for the terminal interface (`ui.Interactive.login`).

use super::connections::set_default_provider;
use super::copilot_login::login_copilot_with;
use super::login::{google_problem, save_key};
use super::*;

// ---- the terminal interface's sign-in helpers ---------------------------------------------------------------- //

/// `/login`'s key row for the TUI: save the key and make the service the default, the same `save_key` the command
/// line uses (`ui.Interactive.command`). The returned lines are what the interface prints in its own scrollback.
pub(crate) fn tui_login_key(
    service: &str,
    key: &str,
    places: Option<&std::collections::BTreeMap<String, String>>,
    model: Option<&str>,
) -> Result<Vec<String>, String> {
    let Some((label, provider, name)) = KEY_SERVICES.iter().find(|entry| entry.0 == service) else {
        return Err(format!("unknown service {service}"));
    };
    let store = Store::new();
    let (said, _) = save_key(
        &store,
        label,
        Some(provider),
        name,
        key,
        true,
        Some(service),
        places,
        model,
    )?;
    Ok(said)
}

/// `/login`'s Vertex rows: only the project is asked for; the credential is the Google Cloud sign-in
/// (`ui.Interactive.login`). Returns the lines the interface prints.
pub(crate) fn tui_login_google(
    service: &str,
    places: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    let Some((label, _)) = crate::service::google_services()
        .iter()
        .find(|(name, _)| *name == service)
        .map(|(name, label)| (*name, *label))
    else {
        return Err(format!("unknown service {service}"));
    };
    let provider = crate::service::provider_of(service).unwrap_or(freehand_providers::CHAT);
    let extra = crate::service::service_settings(service, Some(places), None)?;
    let dropped = set_default_provider(Store::new().root(), provider, &extra)?;
    let project = places.get("project").map(String::as_str).unwrap_or_default();
    let mut lines = vec![format!(
        "New sessions use {label} in the project {project}{}",
        if dropped.is_empty() {
            ".".to_string()
        } else {
            format!(" (removed the previous provider's {})", dropped.join(", "))
        }
    )];
    if let Some(problem) = google_problem() {
        lines.push(problem);
    }
    Ok(lines)
}

/// `/login`'s Copilot row (`ui.Interactive.login`): the storage question is asked by the interface first; this performs
/// the device sign-in and returns the captured output, and whether it completed.
pub(crate) fn tui_login_copilot() -> (Vec<String>, bool) {
    tui_login_copilot_notify(&mut |_| {})
}

/// [`tui_login_copilot`] with every output line handed to `notify` as it is written (F32): the TUI runs this on
/// a worker thread so the device code and browser URL appear immediately while the interface stays responsive.
pub(crate) fn tui_login_copilot_notify(notify: &mut dyn FnMut(&str)) -> (Vec<String>, bool) {
    use std::cell::RefCell;
    use std::rc::Rc;

    struct SinkState<'a> {
        buffer: Vec<u8>,
        lines: Vec<String>,
        notify: &'a mut dyn FnMut(&str),
    }
    impl<'a> SinkState<'a> {
        fn feed(&mut self, bytes: &[u8]) {
            self.buffer.extend_from_slice(bytes);
            while let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let raw: Vec<u8> = self.buffer.drain(..=position).collect();
                let line = String::from_utf8_lossy(&raw[..raw.len().saturating_sub(1)])
                    .trim_end_matches('\r')
                    .to_string();
                (self.notify)(&line);
                self.lines.push(line);
            }
        }
        fn flush_partial(&mut self) {
            if !self.buffer.is_empty() {
                let raw = std::mem::take(&mut self.buffer);
                let line = String::from_utf8_lossy(&raw).trim_end_matches('\r').to_string();
                (self.notify)(&line);
                self.lines.push(line);
            }
        }
    }
    struct Writer<'a>(Rc<RefCell<SinkState<'a>>>);
    impl Write for Writer<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().feed(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let store = Store::new();
    let args = LoginArgs {
        service: Some("copilot".to_string()),
        allow_plaintext: true,
        default: true,
        ..LoginArgs::default()
    };
    let mut invoke = crate::copilot::RealInvoke;
    let state = Rc::new(RefCell::new(SinkState {
        buffer: Vec::new(),
        lines: Vec::new(),
        notify,
    }));
    let mut out = Writer(Rc::clone(&state));
    let mut err = Writer(Rc::clone(&state));
    let code = login_copilot_with(&store, &args, &mut out, &mut err, &mut invoke).unwrap_or(1);
    drop(out);
    drop(err);
    let mut state = state.borrow_mut();
    state.flush_partial();
    let lines = std::mem::take(&mut state.lines);
    (lines, code == 0)
}

/// `/logout`'s ChatGPT revocation for the TUI (`ui.Interactive.command`): the same call the command line makes, with the
/// result split the way the interface prints it.
pub(crate) fn tui_logout_chatgpt(store: &Store) -> (bool, bool) {
    match oauth::logout(store, &oauth::REAL_HTTP, &oauth::SYSTEM_CLOCK) {
        Ok(revoked) => (true, revoked),
        Err(_) => (false, false),
    }
}

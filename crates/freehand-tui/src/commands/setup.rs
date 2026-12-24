use super::*;

// ---- Setup ----------------------------------------------------------------------------------------------------------

pub(crate) fn login(session: &mut dyn Session) -> Outcome {
    let missing = session.credentials_problem();
    let rows = [
        Choice::new("Continue with ChatGPT", "your Plus or Pro plan; opens the browser"),
        Choice::new("Paste an OpenAI API key", "kept in auth.json, never shown"),
        Choice::new("Paste an Anthropic API key", "for Claude models; kept the same way"),
        Choice::new(
            "Another service: OpenRouter, DeepSeek, Gemini…",
            "paste its API key; or a gateway or local server",
        ),
        Choice::new(
            "Continue with GitHub Copilot",
            "your Copilot subscription; requires the optional official SDK",
        ),
    ];
    let prompt = if missing { "Set up Freehand" } else { "Sign in" };
    let pick = match select(session, Question::select(prompt, &rows)) {
        Ok(Some(pick)) => pick,
        Ok(None) => {
            return if missing {
                Outcome::one("Nothing to sign requests with yet: /login brings the choices back.".to_string())
            } else {
                Outcome::say(Vec::new())
            }
        }
        Err(out) => return out,
    };
    let result = session.login(pick);
    if let LoginResult::Pending { lines } = result {
        // Started in the background (F32): the UI keeps running; `App::pump` polls for lines and the result.
        return Outcome::say(lines);
    }
    login_finished(session, result)
}

/// Render a finished sign-in exactly as [`login`] does and adopt the new credential (F32: shared by the
/// synchronous path and the background result delivered through [`Session::poll_login`]).
pub fn login_finished(session: &mut dyn Session, result: LoginResult) -> Outcome {
    let missing = session.credentials_problem();
    let outcome = match result {
        LoginResult::ChatGpt { email, first, lines: sign_in } => {
            let mut lines = sign_in;
            lines.push(format!("Signed in with ChatGPT as {email}."));
            if first {
                lines.push(format!(
                    "You're using your ChatGPT plan — Freehand's requests count toward your ChatGPT plan usage. Manage usage: {USAGE_URL}"
                ));
            }
            Outcome::say(lines)
        }
        LoginResult::KeySaved { label, path, env_name } => {
            let mut lines = vec![format!("{label} API key saved in {path}.")];
            if let Some(name) = env_name {
                lines.push(format!(
                    "{name} is set in the environment and comes first; the saved key is used when it is not."
                ));
            }
            Outcome::say(lines)
        }
        LoginResult::NoKey => Outcome::one("No key given; nothing was saved.".to_string()),
        LoginResult::Gateway { settings_path } => Outcome::say(vec![format!(
            "A gateway (LiteLLM, OpenRouter) or a local server (Ollama, vLLM) is named in {settings_path}: \"api_base\" and \"provider\", or \"gateway\" for one that serves several model families. `freehand login --key-env NAME` saves its key."
        ), format!("How to: docs/gateway.md · {GATEWAY_DOC}")]),
        LoginResult::NothingYet => Outcome::one(
            "Nothing to sign requests with yet: /login brings the choices back.".to_string(),
        ),
        LoginResult::Failed(reason) => Outcome::one(format!("Sign-in failed: {reason}")),
        LoginResult::Lines { lines, failed: _ } => Outcome::say(lines),
        LoginResult::Asked => Outcome::waiting(),
        LoginResult::Pending { lines } => Outcome::say(lines),
        LoginResult::Cancelled => {
            if missing {
                Outcome::one(
                    "Nothing to sign requests with yet: /login brings the choices back.".to_string(),
                )
            } else {
                Outcome::say(Vec::new())
            }
        }
    };
    if let Some(line) = session.adopt_credentials() {
        let mut said = outcome.lines;
        said.push(line);
        return Outcome::say(said);
    }
    outcome
}

pub(crate) fn logout(session: &mut dyn Session) -> Outcome {
    let found = session.removable_credentials();
    if found.is_empty() {
        let mut line = "Nothing to remove: no ChatGPT sign-in and no saved API key.".to_string();
        if !session.credentials().is_empty() {
            line.push_str(" A key in the environment is not Freehand's to remove.");
        }
        return Outcome::one(line);
    }
    let pick = if found.len() == 1 {
        LogoutPick::One(0)
    } else {
        let mut rows: Vec<Choice> = found.iter().map(|c| Choice::new(c.label(), c.detail())).collect();
        rows.push(Choice::new("All of them", "the sign-in and every saved key"));
        let pick = match select(session, Question::select("Remove which credential?", &rows)) {
            Ok(pick) => pick,
            Err(out) => return out,
        };
        match pick {
            Some(i) if i == found.len() => LogoutPick::All,
            Some(i) => LogoutPick::One(i),
            None => return Outcome::say(Vec::new()),
        }
    };
    let mut lines = Vec::new();
    for removed in session.logout(pick) {
        match removed {
            Removed::ChatGpt { done, revoked } => lines.push(
                if done && revoked {
                    "Signed out of ChatGPT."
                } else if done {
                    "Signed out of ChatGPT here; revocation was not confirmed."
                } else {
                    "Still revoking the ChatGPT sign-in in the background."
                }
                .to_string(),
            ),
            Removed::ApiKey { label, env_name } => {
                let mut line = format!("Removed the saved {label}.");
                if let Some(name) = env_name {
                    line.push_str(&format!(" {name} is still set in the environment and stays in use."));
                }
                lines.push(line);
            }
        }
    }
    if session.credentials_problem() {
        lines.push("This session has nothing to sign requests with now: /login.".to_string());
    }
    Outcome::say(lines)
}

pub(crate) fn mcp(arg: &str, session: &mut dyn Session) -> Outcome {
    let known = session.mcp_servers();
    if known.is_empty() {
        return Outcome::one(
            "No MCP servers. Add one from a shell: `freehand mcp add NAME -- COMMAND [ARGS...]` or `freehand mcp add NAME --url URL`."
                .to_string(),
        );
    }
    let names: Vec<&str> = known.iter().map(|s| s.name.as_str()).collect();
    if !arg.is_empty() && !names.contains(&arg) {
        return Outcome::one(format!(
            "No MCP server is called {}; there are: {}.",
            python_repr(arg),
            names.join(", ")
        ));
    }
    let mut name = arg.to_string();
    if name.is_empty() {
        let rows: Vec<Choice> = known
            .iter()
            .map(|s| Choice::new(s.name.clone(), s.description.clone()))
            .collect();
        match select(session, Question::select("MCP servers", &rows)) {
            Ok(Some(i)) => name = known[i].name.clone(),
            Ok(None) => return Outcome::say(Vec::new()),
            Err(out) => return out,
        }
    }
    let description = known
        .iter()
        .find(|s| s.name == name)
        .map(|s| s.description.clone())
        .unwrap_or_default();
    match session.mcp_tools(&name) {
        Err(reason) => Outcome::one(format!("{name}: {reason}")),
        Ok(tools) => {
            let mut lines = vec![format!(
                "{name} · {description} · {} tool{}",
                tools.len(),
                if tools.len() == 1 { "" } else { "s" }
            )];
            let name_w = tools.iter().map(|t| t.name.chars().count()).max().unwrap_or(0);
            for tool in &tools {
                let first = tool.description.trim().lines().next().unwrap_or("");
                lines.push(format!("{:<name_w$}  {}", tool.name, first));
            }
            Outcome::say(lines)
        }
    }
}

pub(crate) fn skills(session: &dyn Session) -> Outcome {
    let found = session.skills();
    if found.is_empty() {
        return Outcome::one("No skills: `freehand skills` says where they go.".to_string());
    }
    let name_w = found.iter().map(|s| s.name.chars().count()).max().unwrap_or(0);
    Outcome::say(
        found
            .iter()
            .map(|skill| format!("{:<name_w$}  {}", skill.name, skill.description))
            .collect(),
    )
}

pub(crate) fn theme(arg: &str, session: &mut dyn Session) -> Outcome {
    let mut lines = Vec::new();
    let mut value = arg.to_string();
    if value.is_empty() {
        let current = if crate::theme::THEMES.contains(&session.theme().as_str()) {
            session.theme()
        } else {
            "auto".to_string()
        };
        let about = "follow terminal appearance; /theme auto refreshes the background";
        let rows: Vec<Choice> = crate::theme::THEMES
            .iter()
            .map(|name| {
                let detail = if *name == current {
                    format!("current · {about}")
                } else if *name == "auto" {
                    about.to_string()
                } else {
                    String::new()
                };
                Choice::new(*name, detail)
            })
            .collect();
        let initial = crate::theme::THEMES.iter().position(|t| *t == current).unwrap_or(0);
        value = match select_at(session, "Theme", &rows, initial) {
            Ok(Some(i)) => crate::theme::THEMES[i].to_string(),
            Ok(None) => String::new(),
            Err(out) => return out,
        };
    }
    if crate::theme::THEMES.contains(&value.as_str()) {
        session.set_theme(&value);
    } else if !value.is_empty() {
        lines.push(format!("/theme takes one of: {}", crate::theme::THEMES.join(", ")));
    }
    let shown = if crate::theme::THEMES.contains(&session.theme().as_str()) {
        session.theme()
    } else {
        "auto".to_string()
    };
    lines.push(format!("Theme: {shown}"));
    Outcome::say(lines)
}

pub(crate) fn vim(arg: &str, session: &mut dyn Session) -> Outcome {
    let on = if arg == "on" || arg == "off" {
        arg == "on"
    } else {
        !session.vim()
    };
    session.set_vim(on);
    Outcome::one(if on {
        "Vim keys in the input: Esc for normal mode (Esc there stops the model), i to type again. /vim turns them off."
    } else {
        "The usual keys in the input again."
    }.to_string())
}

pub(crate) fn mouse(arg: &str, session: &mut dyn Session) -> Outcome {
    let on = if arg == "on" || arg == "off" {
        arg == "on"
    } else {
        !session.mouse()
    };
    session.set_mouse(on);
    Outcome::one(if on {
        "Mouse on: the wheel scrolls the conversation and a drag copies (Option-drag selects as the terminal does). /mouse turns it off."
    } else {
        "Mouse off: select and copy as the terminal does; PgUp and PgDn scroll. /mouse turns it on."
    }.to_string())
}

/// `/help`: the commands by what they are for, then the keys in as many columns as the width takes
/// (`ui.Interactive.help`, keys from `tui.SHORTCUTS` with the two `ui.py` adds at `2173`).
pub(crate) fn help(session: &dyn Session) -> Vec<String> {
    let mut out = Vec::new();
    let name_w = COMMAND_GROUPS
        .iter()
        .flat_map(|(_, group)| group.iter())
        .map(|(name, _)| name.chars().count() + 2)
        .max()
        .unwrap_or(0);
    for (n, (title, group)) in COMMAND_GROUPS.iter().enumerate() {
        if n > 0 {
            out.push(String::new());
        }
        out.push((*title).to_string());
        for (name, about) in *group {
            out.push(format!("{:<name_w$}  {}", format!("  {name}"), about));
        }
    }

    let mut keys: Vec<(&str, &str)> = SHORTCUTS.to_vec();
    keys.push(("\\ enter", "new line"));
    keys.push(("?", "these keys"));
    let key_w = keys.iter().map(|(k, _)| k.chars().count()).max().unwrap_or(0);
    let what_w = keys.iter().map(|(_, w)| w.chars().count()).max().unwrap_or(0);
    let room = session.width().saturating_sub(4);
    let cols = ((room + 2) / (key_w + what_w + 4)).clamp(1, 3);
    let rows = keys.len().div_ceil(cols);

    out.push(String::new());
    out.push("Keys".to_string());
    for r in 0..rows {
        let mut line = String::from("  ");
        for c in 0..cols {
            let i = c * rows + r;
            let (key, what) = keys.get(i).copied().unwrap_or(("", ""));
            write!(line, "{key:<key_w$}  {what:<what_w$}  ").unwrap();
        }
        out.push(line.trim_end().to_string());
    }
    out
}

pub(crate) const SHORTCUTS: &[(&str, &str)] = &[
    ("/", "commands"),
    ("@", "mention a file"),
    ("!", "shell command"),
    ("enter", "send"),
    ("alt+enter", "new line"),
    ("↑ ↓", "history"),
    ("ctrl+r", "search history"),
    ("ctrl+g", "edit in $EDITOR"),
    ("alt+p", "switch model"),
    ("esc", "stop the model"),
    ("esc esc", "rewind, or clear"),
    ("ctrl+o", "command output"),
    ("ctrl+v", "paste an image"),
    ("pgup pgdn", "scroll"),
    ("ctrl+f", "search"),
    ("alt+↑ ↓", "your messages"),
    ("ctrl+l", "redraw"),
    ("ctrl+d", "quit"),
];


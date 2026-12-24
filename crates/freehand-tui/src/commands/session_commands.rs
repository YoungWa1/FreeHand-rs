use super::*;

// ---- Session --------------------------------------------------------------------------------------------------------

pub(crate) fn resume(session: &mut dyn Session) -> Outcome {
    let found = session.sessions();
    if found.is_empty() {
        return Outcome::one("No earlier sessions.".to_string());
    }
    let rows: Vec<Choice> = found
        .iter()
        .map(|row| Choice::new(row.title.clone(), row.detail.clone()))
        .collect();
    let pick = match select(session, Question::select("Resume a session", &rows)) {
        Ok(Some(pick)) => pick,
        Ok(None) => return Outcome::say(Vec::new()),
        Err(out) => return out,
    };
    match session.resume(pick) {
        Some(resumed) if resumed.moved => Outcome::one(format!(
            "This session works in {}: commands and @ files are from there now.",
            resumed.path
        )),
        _ => Outcome::say(Vec::new()),
    }
}

pub(crate) fn rename(arg: &str, session: &mut dyn Session) -> Outcome {
    if arg.is_empty() {
        return Outcome::one("Usage: /rename <title>".to_string());
    }
    session.rename(arg);
    Outcome::one(format!("Renamed: {arg}"))
}

pub(crate) fn status(session: &dyn Session) -> Outcome {
    let status = session.status();
    let row = |label: &str, value: &str| format!("{label:<12}   {value}");
    let cached = if status.input_tokens > 0 {
        format!(
            " ({:.0}% cached)",
            100.0 * status.cached_tokens as f64 / status.input_tokens as f64
        )
    } else {
        String::new()
    };
    let context = match status.context_window {
        Some(window) if window > 0 => format!(
            "{} tokens of {} ({:.0}%)",
            commas(status.context_used),
            commas(window),
            100.0 * status.context_used as f64 / window as f64
        ),
        _ => format!("{} tokens", commas(status.context_used)),
    };
    let credentials = if status.credentials.is_empty() {
        "none: /login".to_string()
    } else {
        status.credentials.join(" · ")
    };
    let mut tokens = format!(
        "in {}{cached} · out {}",
        commas(status.input_tokens),
        commas(status.output_tokens)
    );
    if !status.cost.is_empty() {
        write!(tokens, " · {}", status.cost).unwrap();
    }
    Outcome::say(vec![
        row(
            "Model",
            &format!(
                "{} · {} · {}",
                status.model,
                status.effort,
                if status.provider.is_empty() {
                    "openai-responses"
                } else {
                    status.provider.as_str()
                }
            ),
        ),
        row("Account", &status.plan),
        row("Credentials", &credentials),
        row("Context", &context),
        row(
            "This session",
            &format!(
                "model calls {} · tool calls {} · context edits {}",
                status.model_calls, status.tool_calls, status.transcript_edits
            ),
        ),
        row("Tokens", &tokens),
        row(
            "Extras",
            &format!(
                "{} MCP server{} (/mcp) · {} skill{} (/skills)",
                status.mcp_servers,
                if status.mcp_servers == 1 { "" } else { "s" },
                status.skills,
                if status.skills == 1 { "" } else { "s" }
            ),
        ),
        row("Session", &status.session_path),
    ])
}


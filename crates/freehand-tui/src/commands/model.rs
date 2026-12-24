use super::*;

// ---- Model ----------------------------------------------------------------------------------------------------------

pub(crate) fn model(arg: &str, session: &mut dyn Session) -> Outcome {
    let current = session.model();
    let mut arg = arg.to_string();
    if arg.is_empty() {
        let models = session.models();
        if models.is_empty() {
            return Outcome::one("/model NAME switches to another model.".to_string());
        }
        let rows: Vec<Choice> = models
            .iter()
            .map(|name| Choice::new(name.clone(), if *name == current { "current" } else { "" }))
            .collect();
        let initial = models.iter().position(|name| *name == current).unwrap_or(0);
        arg = match select_at(session, "Model", &rows, initial) {
            Ok(Some(i)) => models[i].clone(),
            Ok(None) => String::new(),
            Err(out) => return out,
        };
    } else if arg != current {
        // A typo taken as it is would be saved and the next call would fail (`ui.Interactive.put_back`).
        let known = session.models();
        if !known.is_empty() && !known.contains(&arg) {
            let close = close_matches(&arg, &known, 3, 0.4);
            let mut rows: Vec<Choice> = close.iter().map(|m| Choice::new(*m, "")).collect();
            rows.push(Choice::new(format!("Use {arg} anyway"), "the service did not list it"));
            rows.push(Choice::new(format!("Keep {current}"), ""));
            let prompt = format!("{arg} is not a model this service lists");
            arg = match select(session, Question::select(&prompt, &rows)) {
                Ok(Some(i)) if i < close.len() => close[i].to_string(),
                Ok(Some(i)) if i == close.len() => arg,
                Ok(_) => String::new(),
                Err(out) => return out,
            };
        }
    }
    let mut lines = Vec::new();
    if !arg.is_empty() {
        let before = session.effort();
        let switched = match session.switch_api(&arg) {
            Ok(Some(api)) => {
                if session.has_items() {
                    lines.push(format!(
                        "Switched to the {api} API; the transcript was converted and earlier reasoning left out."
                    ));
                }
                session.set_model(&arg);
                true
            }
            Ok(None) => {
                session.set_model(&arg);
                true
            }
            Err(reason) => {
                lines.push(reason);
                false
            }
        };
        if switched {
            // `session.model_changes`: an effort the new model does not take becomes the
            // nearest one it does. The per-model defaults that go with it are the session's own (`set_model`), so
            // this only fits the offered list the session reports for the model it now holds.
            let offered = session.model_efforts();
            let fitted = fit_effort(&session.effort(), &offered);
            if fitted != session.effort() {
                session.set_effort(&fitted);
            }
            if session.effort() != before && !offered.is_empty() {
                lines.push(format!(
                    "Reasoning effort: {} \u{2192} {} ({arg} takes {})",
                    effort_label(&before, &offered),
                    effort_label(&session.effort(), &offered),
                    efforts_text(&offered)
                ));
            }
        }
    }
    lines.push(format!("Model: {}", session.model()));
    Outcome::say(lines)
}

pub(crate) fn effort(arg: &str, session: &mut dyn Session) -> Outcome {
    let offered = session.model_efforts();
    let model = session.model();
    if offered.is_empty() {
        return Outcome::one(format!("The reasoning effort of {model} cannot be set."));
    }
    let mut value = arg.to_string();
    // The names the picker shows: "off" is thinking off and, on a model that only turns thinking on or off, "on"
    // is its high level (`ui.Interactive.credentials`).
    if value == "off" || (value == "on" && offer_is_toggle(&offered)) {
        value = if value == "off" {
            "none".to_string()
        } else {
            "high".to_string()
        };
    }
    if value.is_empty() {
        let current = session.effort();
        let rows: Vec<Choice> = offered
            .iter()
            .map(|effort| {
                Choice::new(
                    effort_label(effort, &offered),
                    if *effort == current { "current" } else { "" },
                )
            })
            .collect();
        let initial = offered.iter().position(|effort| *effort == current).unwrap_or(0);
        // `ui.Interactive.credentials`: the effort picker does not filter.
        match select_unfiltered(session, "Reasoning effort", &rows, initial) {
            Ok(Some(i)) => value = offered[i].clone(),
            Ok(None) => value.clear(),
            Err(out) => return out,
        }
    }
    let mut lines = Vec::new();
    if offered.contains(&value) {
        session.set_effort(&value);
    } else if !value.is_empty() {
        lines.push(format!("{model} takes the effort {}", efforts_text(&offered)));
    }
    lines.push(format!(
        "Reasoning effort: {}",
        effort_label(&session.effort(), &offered)
    ));
    Outcome::say(lines)
}

/// `session.fit_effort`: the offered level nearest to *effort*, a higher one on a tie;
/// thinking is never turned off in its place. An empty offered list constrains nothing.
pub(crate) fn fit_effort(effort: &str, offered: &[String]) -> String {
    let fitted = freehand_session::models::fit_effort(&serde_json::Value::String(effort.to_string()), offered);
    match fitted {
        serde_json::Value::String(level) => level,
        // `fit_effort` only returns its input (a string) when nothing constrains it.
        _ => effort.to_string(),
    }
}

/// Whether `offered` is the model that only turns thinking on or off (`offered == ["none", "high"]`).
pub(crate) fn offer_is_toggle(offered: &[String]) -> bool {
    offered.len() == 2 && offered[0] == "none" && offered[1] == "high"
}

/// `effort_label` (`ui.effort_label`): how a level is called. "none" is thinking off, and a model that only turns
/// thinking on or off has "off"/"on".
pub fn effort_label(effort: &str, offered: &[String]) -> String {
    if effort == "none" {
        return "off".to_string();
    }
    if offer_is_toggle(offered) && effort == "high" {
        return "on".to_string();
    }
    effort.to_string()
}

/// `efforts_text` (`ui.efforts_text`): `"low"`, `"low or medium"`, `"low, medium or high"`.
pub fn efforts_text(offered: &[String]) -> String {
    let names: Vec<String> = offered.iter().map(|effort| effort_label(effort, offered)).collect();
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

pub(crate) fn usage(session: &dyn Session) -> Outcome {
    let status = session.status();
    let cached = if status.input_tokens > 0 {
        format!(
            " ({:.0}% cached)",
            100.0 * status.cached_tokens as f64 / status.input_tokens as f64
        )
    } else {
        String::new()
    };
    let cost = if status.cost.is_empty() {
        String::new()
    } else {
        format!(" · {}", status.cost)
    };
    let mut lines = vec![format!(
        "This session: {} model call{} · in {}{cached} · out {}{cost}",
        status.model_calls,
        if status.model_calls == 1 { "" } else { "s" },
        commas(status.input_tokens),
        commas(status.output_tokens)
    )];
    if status.auth == "chatgpt" {
        lines.push(format!("Your ChatGPT plan's usage: {USAGE_URL}"));
    }
    Outcome::say(lines)
}


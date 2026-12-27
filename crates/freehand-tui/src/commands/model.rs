use super::*;

// ---- Model ----------------------------------------------------------------------------------------------------------

pub(crate) fn model(arg: &str, session: &mut dyn Session) -> Outcome {
    let current = session.model();
    let mut arg = arg.to_string();
    if arg.is_empty() {
        // `ui.Interactive.command`: the models this connection lists, then the models of every other saved
        // connection, one list (a tab) each — ←/→ moves between them and a search covers them all, so no model is a
        // long way down a merged list.
        let models = session.models();
        let others = session.other_connection_models();
        if models.is_empty() && others.is_empty() {
            return Outcome::one("/model NAME switches to another model.".to_string());
        }
        let names: Vec<String> = models
            .iter()
            .cloned()
            .chain(others.iter().map(|other| other.model.clone()))
            .collect();
        // One read of the catalog for the whole picker: parsed again for each of a gateway's hundred models it took
        // seconds (`ui.standard_prices`).
        let catalog = session.model_catalog();
        let prices = standard_prices(&names, catalog.as_ref());
        let mut rows: Vec<Choice> = names
            .iter()
            .map(|name| Choice::new(name.clone(), price_hint(prices.get(name))))
            .collect();
        if let Some(i) = models.iter().position(|name| *name == current) {
            rows[i] = Choice::new(
                current.clone(),
                format!("{}  current", rows[i].detail).trim().to_string(),
            );
        }
        // One tab per connection, the session's own first: `cids` keeps the order the connections were found in.
        let mut cids: Vec<String> = Vec::new();
        for other in &others {
            if !cids.contains(&other.connection) {
                cids.push(other.connection.clone());
            }
        }
        let own = match session.connection_name() {
            name if name.is_empty() => "This connection".to_string(),
            name => name,
        };
        let mut tabs = vec![own];
        for cid in &cids {
            let name = others
                .iter()
                .find(|other| &other.connection == cid)
                .map(|other| other.name.clone())
                .unwrap_or_default();
            tabs.push(name);
        }
        let here = "Used for this session and new ones · type a name the list does not have to use it";
        // A conversation that moves to another connection leaves the default for new sessions alone.
        let there = if session.has_items() {
            "Continues this conversation on {} · new sessions keep their default"
        } else {
            "Starts this session on {} · the default for new ones too"
        };
        let found = if session.has_items() {
            "A model of another connection continues this conversation there"
        } else {
            "A model of another connection starts this session there"
        };
        let mut subtitles = vec![here.to_string()];
        for name in tabs.iter().skip(1) {
            subtitles.push(there.replace("{}", name));
        }
        subtitles.push(found.to_string());
        if !prices.is_empty() {
            for subtitle in subtitles.iter_mut() {
                subtitle.push_str("\nStandard USD / 1M tokens · read/write = cache");
            }
        }
        let tab_of: Vec<usize> = std::iter::repeat_n(0usize, models.len())
            .chain(
                others
                    .iter()
                    .map(|other| 1 + cids.iter().position(|cid| *cid == other.connection).unwrap_or(0)),
            )
            .collect();
        let subtitle = subtitles.first().cloned().unwrap_or_default();
        let picker_tabs = Tabs::new(tabs, tab_of, 0, if others.is_empty() { "" } else { "All connections" })
            .map(|tabs| tabs.with_subtitles(subtitles));
        let empty = if others.is_empty() {
            ""
        } else {
            "no models listed here · type a name to use it"
        };
        let initial = models.iter().position(|name| *name == current).unwrap_or(0);
        arg = match select(
            session,
            Question::select_tabs("Model", subtitle, &rows, initial, picker_tabs, empty),
        ) {
            // A row of another connection: a conversation moves there, an unused session starts over there.
            Ok(Some(i)) if i >= models.len() => {
                let other = &others[i - models.len()];
                let switched = if session.has_items() {
                    session.move_connection(&other.connection, &other.name, &other.model)
                } else {
                    session.switch_connection(&other.connection, &other.model)
                };
                return match switched {
                    Ok(lines) => Outcome::say(lines),
                    Err(reason) => Outcome::one(reason),
                };
            }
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

/// The price columns `/model` prints, in the order `ui.standard_prices` reads them.
const PRICE_FIELDS: [&str; 4] = ["input", "cached_input", "cache_write", "output"];

/// Reference prices, not a connection's negotiated rate (`ui.standard_prices`): USD per million tokens, as
/// `("in", "read", "write", "out")` for each model the built-in table or the synced catalog knows.
///
/// *catalog* is the synced catalog's model map (`session.models_cache()["models"]`) and is read once for the whole
/// picker; `None` leaves only the built-in table.
pub fn standard_prices(
    models: &[String],
    catalog: Option<&serde_json::Map<String, serde_json::Value>>,
) -> std::collections::BTreeMap<String, [String; 4]> {
    let mut result = std::collections::BTreeMap::new();
    for model in models {
        let base = freehand_core::pricing::base_model(model);
        let mut prices: Option<[String; 4]> = None;
        if let Some(rates) = freehand_core::pricing::lookup(&base).map(|pricing| pricing.base) {
            prices = Some(price_columns(|field| match field {
                "input" => Some(rates.input),
                "cached_input" => Some(rates.cached_input),
                "cache_write" => Some(rates.cache_write),
                _ => Some(rates.output),
            }));
        } else if let Some(catalog) = catalog {
            // The catalog's entries are the service's own listing: `model`, then the base name, then it lowercased.
            for key in [model.clone(), base.clone(), base.to_lowercase()] {
                let pricing = catalog
                    .get(&key)
                    .and_then(|entry| entry.get("pricing"))
                    .and_then(serde_json::Value::as_object);
                if let Some(pricing) = pricing {
                    prices = Some(price_columns(|field| {
                        pricing.get(field).and_then(serde_json::Value::as_f64)
                    }));
                    break;
                }
            }
        }
        if let Some(prices) = prices {
            result.insert(model.clone(), prices);
        }
    }
    result
}

/// The four amounts of one rate: a per-token price times a million, as `$` and six significant digits, or `—`
/// where the service gave no usable number (`amount()` inside `ui.standard_prices`).
fn price_columns(read: impl Fn(&str) -> Option<f64>) -> [String; 4] {
    PRICE_FIELDS.map(|field| amount(read(field)))
}

fn amount(value: Option<f64>) -> String {
    match value {
        // `not 0 <= value < 1e300`: a negative, a NaN or an infinity is not a price.
        Some(value) if (0.0..1e300).contains(&value) => format!("${}", py_g(value * 1e6, 6)),
        _ => "—".to_string(),
    }
}

/// `ui.price_hint`: the four prices as one dim detail beside a model's name.
pub fn price_hint(prices: Option<&[String; 4]>) -> String {
    let Some([input, read, write, out]) = prices else {
        return String::new();
    };
    format!("in {input}  read {read}  write {write}  out {out}")
}

/// Python's `f"{value:.6g}"`: *precision* significant digits, exponential where the exponent is below −4 or not
/// below the precision, and no trailing zeros either way (`ui.standard_prices`'s `f"${value * 1e6:.6g}"`).
pub fn py_g(value: f64, precision: usize) -> String {
    if !value.is_finite() {
        return format!("{value}");
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let precision = precision.max(1);
    let exponent = value.abs().log10().floor() as i32;
    if exponent < -4 || exponent >= precision as i32 {
        let text = format!("{:.*e}", precision - 1, value);
        let (mantissa, power) = text.split_once('e').unwrap_or((text.as_str(), "0"));
        let power: i32 = power.parse().unwrap_or(0);
        format!(
            "{}e{}{:02}",
            trim_zeros(mantissa),
            if power < 0 { '-' } else { '+' },
            power.abs()
        )
    } else {
        let decimals = (precision as i32 - 1 - exponent).max(0) as usize;
        trim_zeros(&format!("{value:.decimals$}")).to_string()
    }
}

/// Drop the zeros after a decimal point, and the point with them.
fn trim_zeros(text: &str) -> &str {
    if !text.contains('.') {
        return text;
    }
    let text = text.trim_end_matches('0');
    text.strip_suffix('.').unwrap_or(text)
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

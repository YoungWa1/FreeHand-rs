use freehand_core::keys as k;

use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// `stats`

/// `stats.Totals`.
#[derive(Debug, Default, Clone)]
pub(crate) struct Totals {
    pub(crate) sessions: BTreeSet<String>,
    pub(crate) calls: u64,
    pub(crate) input: u64,
    pub(crate) cached: u64,
    pub(crate) written: u64,
    pub(crate) output: u64,
    pub(crate) cost: f64,
    pub(crate) unpriced: u64,
}

impl Totals {
    /// `Totals.add`: a recorded cost wins; otherwise the price table, and an unpriced model is counted but not priced.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add(
        &mut self,
        session: &str,
        model: Option<&str>,
        calls: u64,
        input: u64,
        cached: u64,
        written: u64,
        output: u64,
        cost: Option<f64>,
    ) {
        self.sessions.insert(session.to_string());
        self.calls += calls;
        self.input += input;
        self.cached += cached;
        self.written += written;
        self.output += output;
        match cost {
            Some(cost) => self.cost += cost,
            None => match estimate(model, input, cached, written, output) {
                Some(cost) => self.cost += cost,
                None => self.unpriced += input,
            },
        }
    }

    pub(crate) fn merge(&mut self, other: &Totals) {
        self.sessions.extend(other.sessions.iter().cloned());
        self.calls += other.calls;
        self.input += other.input;
        self.cached += other.cached;
        self.written += other.written;
        self.output += other.output;
        self.cost += other.cost;
        self.unpriced += other.unpriced;
    }
}

/// `stats.estimate`: the built-in table at API prices, no long-context tier.
pub(crate) fn estimate(model: Option<&str>, input: u64, cached: u64, written: u64, output: u64) -> Option<f64> {
    let name = model.unwrap_or("");
    let pricing = lookup_pricing(name).or_else(|| lookup_pricing(&base_model(name)))?;
    let rates = pricing.base;
    let plain = input.saturating_sub(cached).saturating_sub(written);
    Some(
        plain as f64 * rates.input
            + cached as f64 * rates.cached_input
            + written as f64 * rates.cache_write
            + output as f64 * rates.output,
    )
}

/// One `by` key: `"{tool}|{model}"`, exactly the key `stats.py` builds, split in `report`.
pub(crate) fn add_group(by: &mut Vec<(String, Totals)>, key: String, totals: Totals) {
    match by.iter_mut().find(|(existing, _)| *existing == key) {
        Some((_, group)) => group.merge(&totals),
        None => by.push((key, totals)),
    }
}

pub(crate) fn meta_u64(meta: &Value, key: &str) -> u64 {
    meta.get(key)
        .and_then(Value::as_f64)
        .filter(|value| *value >= 0.0)
        .map(|value| value as u64)
        .unwrap_or(0)
}

pub(crate) fn value_u64(value: Option<&Value>) -> u64 {
    value
        .and_then(Value::as_f64)
        .filter(|value| *value >= 0.0)
        .map(|value| value as u64)
        .unwrap_or(0)
}

pub(crate) fn modified_secs(path: &Path) -> f64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|age| age.as_secs_f64())
        .unwrap_or(0.0)
}

pub(crate) fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_secs_f64())
        .unwrap_or(0.0)
}

/// `stats.freehand`: each session's recorded usage, models priced from its config.
pub(crate) fn collect_freehand(since: f64, home: &Path, by: &mut Vec<(String, Totals)>) {
    let Ok(sessions) = store::list(&paths::sessions_dir_under(home)) else {
        return;
    };
    for session in sessions {
        if session.meta.updated < since {
            continue;
        }
        // `stats.py` (0.2.0): `osutil.read_text` for `config.json`, so a file another process is replacing is waited
        // for rather than counted as a session with no model.
        let config = freehand_core::fsutil::read_text(paths::config_json(&session.dir))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or(Value::Null);
        let model = config.get(k::MODEL).and_then(Value::as_str).map(str::to_string);
        let meta = freehand_core::fsutil::read_text(paths::meta_json(&session.dir))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or(Value::Null);
        // `float(m.get("cost_usd") or 0) if m.get("cost_known", True) else None` (`stats.freehand`).
        let known = meta.get("cost_known").map(py_truthy).unwrap_or(true);
        let cost = if known {
            Some(meta.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0))
        } else {
            None
        };
        let mut totals = Totals::default();
        totals.add(
            &session.meta.id,
            model.as_deref(),
            meta_u64(&meta, "model_calls"),
            meta_u64(&meta, "input_tokens"),
            meta_u64(&meta, "cached_tokens"),
            meta_u64(&meta, "cache_write_tokens"),
            meta_u64(&meta, "output_tokens"),
            cost,
        );
        add_group(by, format!("Freehand|{}", model.as_deref().unwrap_or("None")), totals);
    }
}

/// Every file below `root` whose name matches a shape, sorted, so the order does not depend on the filesystem.
pub(crate) fn walk_files(root: &Path, matches: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .file_name()
                .map(|name| matches(&name.to_string_lossy()))
                .unwrap_or(false)
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// `stats.codex`: `~/.codex/sessions/**/rollout-*.jsonl`, the last cumulative token count.
pub(crate) fn collect_codex(since: f64, user_home: &Path, by: &mut Vec<(String, Totals)>) {
    let root = user_home.join(".codex").join("sessions");
    for path in walk_files(&root, &|name| name.starts_with("rollout-") && name.ends_with(".jsonl")) {
        if modified_secs(&path) < since {
            continue;
        }
        let mut model: Option<String> = None;
        let mut total: Option<Value> = None;
        let mut calls = 0u64;
        for line in freehand_core::fsutil::read_text(&path).unwrap_or_default().lines() {
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let payload = event.get("payload").cloned().unwrap_or(Value::Null);
            match event.get("type").and_then(Value::as_str) {
                Some("turn_context") => {
                    if let Some(name) = payload.get("model").and_then(Value::as_str) {
                        model = Some(name.to_string());
                    }
                }
                Some("event_msg")
                    if payload.get("type").and_then(Value::as_str) == Some("token_count")
                        && payload.get("info").map(py_truthy).unwrap_or(false) =>
                {
                    calls += 1;
                    if let Some(usage) = payload.get("info").and_then(|info| info.get("total_token_usage")) {
                        total = Some(usage.clone());
                    }
                }
                _ => {}
            }
        }
        if let Some(total) = total {
            let session = path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut totals = Totals::default();
            totals.add(
                &session,
                model.as_deref(),
                calls,
                value_u64(total.get("input_tokens")),
                value_u64(total.get("cached_input_tokens")),
                value_u64(total.get("cache_write_input_tokens")),
                value_u64(total.get("output_tokens")),
                None,
            );
            add_group(by, format!("Codex|{}", model.as_deref().unwrap_or("None")), totals);
        }
    }
}

/// `stats.claude_code`: assistant usage entries, deduplicated by message and request id.
pub(crate) fn collect_claude_code(since: f64, user_home: &Path, by: &mut Vec<(String, Totals)>) {
    let root = user_home.join(".claude").join("projects");
    let Ok(projects) = fs::read_dir(&root) else {
        return;
    };
    let mut files: Vec<PathBuf> = Vec::new();
    for project in projects.flatten() {
        if !project.path().is_dir() {
            continue;
        }
        if let Ok(entries) = fs::read_dir(project.path()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .file_name()
                    .map(|name| name.to_string_lossy().ends_with(".jsonl"))
                    .unwrap_or(false)
                {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    for path in files {
        if modified_secs(&path) < since {
            continue;
        }
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        let session = path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        for line in freehand_core::fsutil::read_text(&path).unwrap_or_default().lines() {
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if event.get("type").and_then(Value::as_str) != Some("assistant") {
                continue;
            }
            let message = event.get("message").cloned().unwrap_or(Value::Null);
            let Some(usage) = message.get("usage").filter(|usage| py_truthy(usage)) else {
                continue;
            };
            let key = (
                message.get("id").map(py_str).unwrap_or_default(),
                event.get("requestId").map(py_str).unwrap_or_default(),
            );
            if !seen.insert(key) {
                continue;
            }
            let read = value_u64(usage.get("cache_read_input_tokens"));
            let written = value_u64(usage.get("cache_creation_input_tokens"));
            let model = message.get("model").and_then(Value::as_str).map(str::to_string);
            let mut totals = Totals::default();
            totals.add(
                &session,
                model.as_deref(),
                1,
                value_u64(usage.get("input_tokens")) + read + written,
                read,
                written,
                value_u64(usage.get("output_tokens")),
                None,
            );
            add_group(
                by,
                format!("Claude Code|{}", model.as_deref().unwrap_or("None")),
                totals,
            );
        }
    }
}

/// `stats.collect`: Freehand first, then the two foreign logs, in this order.
pub(crate) fn collect(days: f64) -> Vec<(String, Totals)> {
    let since = now_secs() - days * 86_400.0;
    let home = paths::home();
    let user = user_home();
    let mut by: Vec<(String, Totals)> = Vec::new();
    collect_freehand(since, &home, &mut by);
    collect_codex(since, &user, &mut by);
    collect_claude_code(since, &user, &mut by);
    by
}

/// Python's `f"{n:,}"` for the two decimal places a cost has.
pub(crate) fn thousands_fixed(value: f64) -> String {
    let text = format!("{value:.2}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, "00"));
    let digits: Vec<char> = whole.chars().collect();
    let mut out = String::new();
    for (index, ch) in digits.iter().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*ch);
    }
    out.push('.');
    out.push_str(fraction);
    out
}

/// `stats.report`: the fixed-width table, grouped by tool (or tool and model).
pub(crate) fn report(by: &[(String, Totals)], by_model: bool) -> Vec<String> {
    let mut groups: Vec<(String, Totals)> = Vec::new();
    for (key, totals) in by {
        let (tool, model) = key.split_once('|').unwrap_or((key.as_str(), ""));
        let name = if by_model {
            format!("{tool} · {model}")
        } else {
            tool.to_string()
        };
        match groups.iter_mut().find(|(existing, _)| *existing == name) {
            Some((_, group)) => group.merge(totals),
            None => groups.push((name, totals.clone())),
        }
    }
    // Python sorts by `-input`: a stable sort, so equal groups keep the insertion order Freehand/Codex/Claude have.
    groups.sort_by_key(|group| std::cmp::Reverse(group.1.input));
    let width = groups
        .iter()
        .map(|(name, _)| name.chars().count())
        .chain(std::iter::once(8))
        .max()
        .unwrap_or(8);
    let mut rows = vec![format!(
        "{:<width$}  sessions   calls     input  cached    output  est. cost at API prices",
        "",
        width = width
    )];
    for (name, group) in &groups {
        let cached = if group.input > 0 {
            format!("{:.0}%", 100.0 * group.cached as f64 / group.input as f64)
        } else {
            "-".to_string()
        };
        let mut cost = format!("${}", thousands_fixed(group.cost));
        if group.unpriced > 0 {
            cost.push_str(" + unpriced");
        }
        rows.push(format!(
            "{:<width$}  {:>8}  {:>6}  {:>7.2}M  {:>6}  {:>7.3}M  {}",
            name,
            group.sessions.len(),
            group.calls,
            group.input as f64 / 1e6,
            cached,
            group.output as f64 / 1e6,
            cost,
            width = width
        ));
    }
    rows
}

/// Python's `f"{days:g}"`: an integral float loses the `.0`, everything else prints as Rust's `Display` does for the
/// values a `--days` flag can carry (no exponent for the ranges upstream's command accepts).
pub(crate) fn python_g(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e16 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// `freehand stats [--days D] [--by-model]` (`cli.cmd_gc`): token use over the window, one row per tool (or
/// per tool and model).
pub fn stats(days: f64, by_model: bool) -> Result<i32, String> {
    let by = collect(days);
    println!(
        "Token use in the last {} days (Freehand sessions; Codex and Claude Code from their local logs)",
        python_g(days)
    );
    for line in report(&by, by_model) {
        println!("{line}");
    }
    if by.is_empty() {
        println!("Nothing recorded in this period.");
    }
    Ok(0)
}

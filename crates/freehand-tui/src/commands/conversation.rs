use super::*;

// ---- Conversation ---------------------------------------------------------------------------------------------------

pub(crate) fn diff(arg: &str, session: &mut dyn Session) -> Outcome {
    let every = arg == "all" || arg.starts_with("all ");
    let path = if every { arg[3..].trim() } else { arg };
    let path = if path.is_empty() { None } else { Some(path) };
    match session.diff(every, path) {
        DiffState::Disabled(reason) => Outcome::one(reason.replace("undo is off", "there are no file checkpoints")),
        DiffState::NoEntries => {
            Outcome::one("Nothing to compare with yet: the files are recorded when you send a message.".to_string())
        }
        DiffState::Compared(report) => {
            let which = if every && report.entries > 1 {
                "your first message"
            } else {
                "your last message"
            };
            let mut since = format!("since {which}, “{}”", report.label);
            if !every && report.entries > 1 {
                since.push_str(" (/diff all: the whole session)");
            }
            if report.files.is_empty() {
                return Outcome::one(match path {
                    Some(p) => format!("No file changes {since} in {p}."),
                    None => format!("No file changes {since}."),
                });
            }
            Outcome::say(diff_lines(&report, &since))
        }
    }
}

pub(crate) fn diff_lines(report: &DiffReport, since: &str) -> Vec<String> {
    let added_total: u64 = report.files.iter().filter_map(|f| f.added).sum();
    let removed_total: u64 = report.files.iter().filter_map(|f| f.removed).sum();
    let mut out = Vec::new();
    out.push(format!(
        "{} file{} changed {} · +{} −{}",
        report.files.len(),
        if report.files.len() == 1 { "" } else { "s" },
        since,
        added_total,
        removed_total,
    ));

    // A row per file: `A/M/D | path | +n | −m`, binary files saying `binary` (`ui.Interactive.start_over`).
    let cells: Vec<(String, String, String, String)> = report
        .files
        .iter()
        .map(|f| {
            let added = match f.added {
                Some(0) | None => String::new(),
                Some(n) => format!("+{n}"),
            };
            let removed = match f.removed {
                Some(0) | None => String::new(),
                Some(n) => format!("−{n}"),
            };
            let (added, removed) = match (f.added, f.removed) {
                (None, _) | (_, None) => ("binary".to_string(), String::new()),
                _ => (added, removed),
            };
            (f.status.to_string(), f.path.clone(), added, removed)
        })
        .collect();
    let mark_w = cells.iter().map(|c| c.0.chars().count()).max().unwrap_or(1);
    let path_w = cells.iter().map(|c| c.1.chars().count()).max().unwrap_or(0);
    let add_w = cells.iter().map(|c| c.2.chars().count()).max().unwrap_or(0);
    let rem_w = cells.iter().map(|c| c.3.chars().count()).max().unwrap_or(0);
    for (mark, path, added, removed) in cells {
        let line = format!(
            "{:<mark_w$}  {:<path_w$}  {:>add_w$}  {:>rem_w$}",
            mark, path, added, removed
        );
        out.push(line.trim_end().to_string());
    }

    // The diff itself (`ui.DIFF_LINES`): a file header keeps its path, and the lines that only say how a patch
    // was written are left out; past `DIFF_LINES` it says how to narrow it.
    let lines: Vec<&str> = report.patch.lines().collect();
    let marked = lines
        .iter()
        .filter(|line| matches!(line.chars().next(), Some('+') | Some('-') | Some(' ') | Some('@')))
        .count();
    let mut shown = 0usize;
    for line in &lines {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            out.push(String::new());
            out.push(rest.rsplit_once(" b/").map_or(rest, |(_, path)| path).to_string());
            continue;
        }
        if line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("new file mode")
            || line.starts_with("deleted file mode")
            || line.starts_with("old mode")
            || line.starts_with("new mode")
            || line.starts_with("similarity index")
        {
            continue;
        }
        shown += 1;
        if shown > DIFF_LINES {
            let left = marked.saturating_sub(DIFF_LINES).max(1);
            out.push(format!(
                "… about {left} more lines · /diff PATH shows one file or folder"
            ));
            break;
        }
        out.push((*line).to_string());
    }
    out
}

pub(crate) fn undo(session: &mut dyn Session) -> Outcome {
    match session.undo() {
        UndoState::Disabled(reason) => Outcome::one(reason),
        UndoState::Nothing => Outcome::one("Nothing to undo in this session.".to_string()),
        UndoState::NoChanges { label } => Outcome::one(format!(
            "No file changes since before “{label}”. /undo again to go further back."
        )),
        UndoState::Changes { label, files } => {
            let names = |status: char| match status {
                'A' => "remove (added)",
                'M' => "restore",
                'D' => "restore (deleted)",
                _ => "",
            };
            let mut lines = vec![format!("Restore the files to how they were before “{label}”:")];
            for (status, path) in files.iter().take(30) {
                let what = match names(*status) {
                    "" => status.to_string(),
                    named => named.to_string(),
                };
                lines.push(format!("  {:<18}{}", what, path));
            }
            if files.len() > 30 {
                lines.push(format!("  … {} more", files.len() - 30));
            }
            // "No, keep them" first: Enter by habit must not put files back (`ui.Interactive.undo`).
            let answers = [
                Choice::new("No, keep them", ""),
                Choice::new("Yes, restore these files", ""),
            ];
            let pick = match select(session, Question::confirm("Undo these changes?", &answers)) {
                Ok(pick) => pick,
                Err(out) => return out.asked(lines),
            };
            if pick != Some(1) {
                lines.push("Kept.".to_string());
                return Outcome::say(lines);
            }
            let done = session.restore().len();
            lines.push(format!(
                "Undone: {} file{} restored. The model will be told with your next message.",
                done,
                if done == 1 { "" } else { "s" }
            ));
            Outcome::say(lines)
        }
    }
}

pub(crate) fn copy(arg: &str, session: &mut dyn Session) -> Outcome {
    let (what, rest) = arg.split_once(' ').map_or((arg, ""), |(a, b)| (a, b.trim()));
    let code = what == "code";
    let nth = if code { rest } else { what };
    if !nth.is_empty() && !nth.chars().all(|c| c.is_ascii_digit()) {
        return Outcome::one("Use /copy, /copy N (the Nth reply from the end) or /copy code.".to_string());
    }
    let n: usize = if nth.is_empty() { 1 } else { nth.parse().unwrap_or(1) };
    let replies = session.replies();
    if replies.is_empty() {
        return Outcome::one("No reply to copy yet.".to_string());
    }
    if n == 0 || n > replies.len() {
        return Outcome::one(format!(
            "There {} {} {} to copy from.",
            if replies.len() == 1 { "is" } else { "are" },
            replies.len(),
            if replies.len() == 1 { "reply" } else { "replies" }
        ));
    }
    let mut text = replies[replies.len() - n].clone();
    let mut which = if n == 1 {
        "last reply".to_string()
    } else {
        format!("reply {n} from the end")
    };
    if code {
        let blocks = code_blocks(&text);
        if blocks.is_empty() {
            return Outcome::one(format!("No code block in the model's {which}."));
        }
        let mut pick = 0usize;
        if blocks.len() > 1 {
            let rows: Vec<Choice> = blocks
                .iter()
                .map(|(lang, body)| {
                    let first = body.trim().lines().next().unwrap_or("");
                    Choice::new(
                        fit(first, 70),
                        format!(
                            "{} · {} lines",
                            if lang.is_empty() { "text" } else { lang.as_str() },
                            body.matches('\n').count() + 1
                        ),
                    )
                })
                .collect();
            match select(session, Question::select("Copy which code block?", &rows)) {
                Ok(Some(i)) => pick = i,
                Ok(None) => return Outcome::say(Vec::new()),
                Err(out) => return out,
            }
        }
        text = blocks[pick].1.clone();
        which = format!("code block from the {which}");
    }
    let characters = text.chars().count();
    session.clipboard(&text);
    Outcome::one(format!(
        "Copied the model's {which} ({} characters).",
        commas(characters as u64)
    ))
}

/// The fenced code blocks of a reply, as (language, code) (`ui.Renderer.reply`).
pub(crate) fn code_blocks(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let indent = line.len() - line.trim_start_matches(' ').len();
        let opener = if indent <= 3 {
            line.trim_start()
                .strip_prefix("```")
                .or_else(|| line.trim_start().strip_prefix("~~~"))
        } else {
            None
        };
        let Some(rest) = opener else {
            i += 1;
            continue;
        };
        let fence = if line.trim_start().starts_with("```") {
            "```"
        } else {
            "~~~"
        };
        let lang = rest.trim().to_string();
        let mut body = Vec::new();
        let mut j = i + 1;
        let mut closed = false;
        while j < lines.len() {
            let close = lines[j];
            let close_indent = close.len() - close.trim_start_matches(' ').len();
            let trimmed = close.trim_start();
            if close_indent <= 3 && trimmed.starts_with(fence) && trimmed[fence.len()..].trim().is_empty() {
                closed = true;
                break;
            }
            body.push(lines[j]);
            j += 1;
        }
        if closed {
            blocks.push((lang, body.join("\n")));
        }
        i = j + 1;
    }
    blocks
}

/// Esc Esc / `/rewind` (`ui.Interactive.messages`): pick one of the person's messages, choose conversation/files/both, and
/// put the message back in the input. The session does the restore; this is the picker and the conflict question.
pub(crate) fn rewind(session: &mut dyn Session) -> Outcome {
    let points = session.rewind_points();
    if points.is_empty() {
        return Outcome::one("Nothing to rewind yet.".to_string());
    }
    let rows: Vec<Choice> = points
        .iter()
        .map(|point| Choice::new(point.first.clone(), point.when.clone()))
        .collect();
    let pick = match select_at(session, "Rewind", &rows, rows.len().saturating_sub(1)) {
        Ok(Some(index)) => index,
        Ok(None) => return Outcome::say(Vec::new()),
        Err(out) => return out,
    };
    let point = &points[pick];
    let files = format!("{} file{}", point.files, if point.files == 1 { "" } else { "s" });
    let mut options: Vec<Choice> = Vec::new();
    if point.files > 0 && point.can_talk {
        options.push(Choice::new(
            "Restore code and conversation",
            format!("{files} and everything from this message on"),
        ));
    }
    if point.can_talk {
        options.push(Choice::new("Restore conversation", "keep the files as they are"));
    }
    if point.files > 0 {
        options.push(Choice::new("Restore code", format!("{files}; keep the conversation")));
    }
    if options.is_empty() {
        return Outcome::one(
            "Nothing to restore: the files have not changed since, and a context edit took this message out of              the transcript."
                .to_string(),
        );
    }
    options.push(Choice::new("Never mind", ""));
    let choice = match select_unfiltered(session, &format!("Rewind to before “{}”", point.first), &options, 0) {
        Ok(Some(index)) => index,
        Ok(None) => return Outcome::say(Vec::new()),
        Err(out) => return out,
    };
    let label = options[choice].label.clone();
    if label == "Never mind" {
        return Outcome::say(Vec::new());
    }
    let code = label.contains("code");
    let talk = label.contains("conversation");
    let mut force = false;
    loop {
        match session.rewind_apply(pick, code, talk, force) {
            Ok((text, lines)) => {
                let mut outcome = Outcome::say(lines);
                outcome.prefill = Some(text);
                return outcome;
            }
            Err(reason) if reason == "conflict" && !force => {
                let rows = [
                    Choice::new("No, keep my changes", "nothing is restored"),
                    Choice::new("Yes, overwrite them", "/undo right after puts them back"),
                ];
                match session.ask(Question::confirm("Overwrite those changes too?", &rows)) {
                    None => return Outcome::waiting(),
                    Some(Answer::Picked(1)) => {
                        force = true;
                        continue;
                    }
                    Some(_) => return Outcome::say(Vec::new()),
                }
            }
            Err(reason) => {
                return Outcome::one(format!("The files could not be restored: {reason}"));
            }
        }
    }
}

pub(crate) fn context(session: &mut dyn Session) -> Outcome {
    match session.edit_context() {
        Ok(true) => Outcome::one(
            "Your edits are sent with the next message (an invalid edit is reported and ignored).".to_string(),
        ),
        Ok(false) => Outcome::one("The context is unchanged.".to_string()),
        Err(reason) => Outcome::one(format!("/context failed, {reason}")),
    }
}

pub(crate) fn thinking(arg: &str, session: &mut dyn Session) -> Outcome {
    let mode = if arg.is_empty() {
        let about = [
            (
                "titles",
                "not in the conversation (the default; -p prints one line per step)",
            ),
            ("full", "each step's whole summary in the conversation"),
            ("off", "nothing anywhere"),
        ];
        let current = session.thinking();
        let rows: Vec<Choice> = about.iter().map(|(mode, detail)| Choice::new(*mode, *detail)).collect();
        match select(session, Question::select_at("Reasoning summaries", "", &rows, 0)) {
            Ok(Some(i)) => about[i].0.to_string(),
            Ok(None) => current,
            Err(out) => return out,
        }
    } else {
        arg.to_string()
    };
    let mut lines = Vec::new();
    let mode = if THINKING.contains(&mode.as_str()) {
        session.set_thinking(&mode);
        mode
    } else {
        lines.push(format!("use one of: {}", THINKING.join(", ")));
        session.thinking()
    };
    lines.push(format!(
        "Reasoning summaries: {mode} (the full text is always kept in the transcript)"
    ));
    Outcome::say(lines)
}

pub(crate) fn export(arg: &str, session: &mut dyn Session) -> Outcome {
    match session.export(if arg.is_empty() { None } else { Some(arg) }) {
        Ok(path) => Outcome::one(format!("Saved {path}")),
        Err(reason) => Outcome::one(format!("/export failed, {reason}")),
    }
}


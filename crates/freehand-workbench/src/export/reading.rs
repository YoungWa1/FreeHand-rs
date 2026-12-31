use super::*;

// ---------------------------------------------------------------------------------------------------------------
// Reading a session: the journal, the calls and replies still in the transcript, and the images it kept.

/// `export._journal_lines`: the journal's raw bytes, one line per LF.
///
/// Only LF separates JSONL records; Unicode line separators can be part of the message being rewound. The Python
/// reader iterates the binary stream, which splits on `\n` alone, so `str::lines` (which also handles `\r`) is not
/// the same fold.
pub(crate) fn each_journal_line(dir: &Path, mut visit: impl FnMut(&[u8])) {
    let Ok(file) = std::fs::File::open(dir.join("log").join("journal.jsonl")) else {
        return;
    };
    let mut reader = std::io::BufReader::new(file);
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match reader.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => return,
            Ok(_) => visit(&raw),
        }
    }
}

/// `export.journal`: the journal's lines, bad ones skipped.
pub fn journal(dir: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    each_journal_line(dir, |raw| {
        if let Ok(value) = serde_json::from_slice::<Value>(raw) {
            out.push(value);
        }
    });
    out
}

pub(crate) fn is_byte_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

pub(crate) fn skip_bytes_space(raw: &[u8], at: &mut usize) {
    while *at < raw.len() && is_byte_space(raw[*at]) {
        *at += 1;
    }
}

pub(crate) fn take_literal(raw: &[u8], at: &mut usize, literal: &[u8]) -> bool {
    if raw.get(*at..).is_some_and(|rest| rest.starts_with(literal)) {
        *at += literal.len();
        true
    } else {
        false
    }
}

/// The quoted bytes after `"kind": "`, without the closing quote: `[^"\\]*`.
pub(crate) fn take_quoted_bytes<'a>(raw: &'a [u8], at: &mut usize) -> Option<&'a [u8]> {
    if !take_literal(raw, at, b"\"") {
        return None;
    }
    let start = *at;
    while *at < raw.len() && raw[*at] != b'"' && raw[*at] != b'\\' {
        *at += 1;
    }
    if *at < raw.len() && raw[*at] == b'"' {
        Some(&raw[start..*at])
    } else {
        None
    }
}

/// Skip one `<scalar>` of `[^,}\s]+`.
pub(crate) fn take_scalar(raw: &[u8], at: &mut usize) -> bool {
    let start = *at;
    while *at < raw.len() && !matches!(raw[*at], b',' | b'}') && !is_byte_space(raw[*at]) {
        *at += 1;
    }
    *at > start
}

/// The kind captured by `_KIND_FIRST` or `_KIND_JOURNAL`, when the record starts with the documented prefix.
/// `None` means the line has to be parsed in full.
pub(crate) fn kind_prefix(raw: &[u8]) -> Option<Vec<u8>> {
    let mut at = 0usize;
    skip_bytes_space(raw, &mut at);
    if !take_literal(raw, &mut at, b"{") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if take_literal(raw, &mut at, b"\"kind\"") {
        skip_bytes_space(raw, &mut at);
        if !take_literal(raw, &mut at, b":") {
            return None;
        }
        skip_bytes_space(raw, &mut at);
        return take_quoted_bytes(raw, &mut at).map(<[u8]>::to_vec);
    }
    if !take_literal(raw, &mut at, b"\"ts\"") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if !take_literal(raw, &mut at, b":") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if !take_scalar(raw, &mut at) {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if !take_literal(raw, &mut at, b",") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if take_literal(raw, &mut at, b"\"turn\"") {
        skip_bytes_space(raw, &mut at);
        if !take_literal(raw, &mut at, b":") {
            return None;
        }
        skip_bytes_space(raw, &mut at);
        if !take_scalar(raw, &mut at) {
            return None;
        }
        skip_bytes_space(raw, &mut at);
        if !take_literal(raw, &mut at, b",") {
            return None;
        }
        skip_bytes_space(raw, &mut at);
    }
    if !take_literal(raw, &mut at, b"\"kind\"") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    if !take_literal(raw, &mut at, b":") {
        return None;
    }
    skip_bytes_space(raw, &mut at);
    take_quoted_bytes(raw, &mut at).map(<[u8]>::to_vec)
}

/// `export.asked_count`: how many messages the person sent as turns, without rebuilding the timeline.
///
/// Huge tool/reply records are skipped by their leading kind without parsing the JSON. A malformed line is skipped
/// exactly as `json.loads` fails on it; a rewind cuts the count back to `users`.
pub fn asked_count(dir: &Path) -> usize {
    let mut count = 0usize;
    each_journal_line(dir, |raw| {
        if let Some(kind) = kind_prefix(raw) {
            if kind != b"user" && kind != b"rewind" {
                return;
            }
        }
        let Ok(event) = serde_json::from_slice::<Value>(raw) else {
            return;
        };
        match event.get("kind").and_then(Value::as_str) {
            Some("user") => {
                if !py_truthy(event.get("context_only")) && !py_truthy(event.get("queued")) {
                    count += 1;
                }
            }
            Some("rewind") => {
                let n = int_or_zero(event.get("users")).max(0) as usize;
                if n < count {
                    count = n;
                }
            }
            _ => {}
        }
    });
    count
}

/// `export.journal`: a tool call's arguments, reconstructing the three shapes an old journal can hold.
pub fn tool_args(raw: &str, known: &Map<String, Value>) -> Map<String, Value> {
    let source = if raw.is_empty() { "{}" } else { raw };
    // `json.loads` succeeding on a non-dict ends the fallback: `[]` and `"123"` become `{}`, not `_truncated`.
    if let Ok(value) = serde_json::from_str::<Value>(source) {
        return match value {
            Value::Object(map) => map,
            _ => Map::new(),
        };
    }
    if let Some(Value::Object(map)) = known.get(raw) {
        return map.clone();
    }
    if let Some((key, body)) = partial_prefix(raw) {
        let chars: Vec<char> = body.chars().collect();
        for cut in 0..8 {
            let end = chars.len().saturating_sub(cut);
            let candidate: String = chars[..end].iter().collect();
            let quoted = format!("\"{candidate}\"");
            if let Ok(Value::String(value)) = serde_json::from_str::<Value>(&quoted) {
                let mut map = Map::new();
                map.insert(key.clone(), Value::String(value));
                map.insert("_partial".to_string(), Value::Bool(true));
                return map;
            }
        }
    }
    let mut map = Map::new();
    map.insert("_truncated".to_string(), Value::String(raw.to_string()));
    map
}

/// `re.match(r'\{"(\w+)": "', raw)` → the key and what follows the opening quote.
pub(crate) fn partial_prefix(raw: &str) -> Option<(String, String)> {
    let rest = raw.strip_prefix("{\"")?;
    let key_end = rest.find("\": \"")?;
    let key = &rest[..key_end];
    if key.is_empty() || !key.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        return None;
    }
    Some((key.to_string(), rest[key_end + 4..].to_string()))
}

/// `export.user_text`: a message as the person wrote it, without the project context block.
pub fn user_text(text: &str) -> String {
    let text = if let Some(rest) = text.strip_prefix("<context>") {
        match rest.split_once("</context>") {
            Some((_, after)) => after,
            None => "",
        }
    } else {
        text
    };
    py_strip(text)
}

/// `export.journal`: tool calls and replies still in `transcript.json`, keyed the way the old journal cut them.
pub fn known_calls(dir: &Path) -> Map<String, Value> {
    let mut out = Map::new();
    let Ok(text) = freehand_core::fsutil::read_text(dir.join("transcript.json")) else {
        return out;
    };
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return out;
    };
    let items = match &data {
        Value::Object(map) => map.get("items").cloned().unwrap_or(Value::Null),
        other => other.clone(),
    };
    let Value::Array(items) = items else {
        return out;
    };
    for item in items {
        let Value::Object(item) = item else {
            continue;
        };
        if item.get("role").and_then(Value::as_str) == Some("assistant") {
            if let Some(Value::Array(content)) = item.get("content") {
                let joined: String = content
                    .iter()
                    .filter_map(|part| part.as_object())
                    .map(|part| py_str_or(part.get("text"), ""))
                    .collect();
                if joined.chars().count() > OLD_TEXT_CUT {
                    let cut: String = joined.chars().take(OLD_TEXT_CUT).collect();
                    out.insert(format!("text:{cut}"), Value::String(joined.clone()));
                }
            }
        }
        if let Some(Value::String(raw)) = item.get("arguments") {
            if let Ok(Value::Object(args)) = serde_json::from_str::<Value>(raw) {
                let key = py_json_dumps(&Value::Object(args.clone()));
                let key: String = key.chars().take(3000).collect();
                out.insert(key, Value::Object(args));
            }
        }
    }
    out
}

/// One entry of the folded timeline (`export.timeline`), in the order the export renders them.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // a page timeline holds a few hundred of these; boxing would only add indirection
pub enum TimelineEntry {
    User {
        text: String,
        queued: bool,
        images: usize,
        ts: Value,
        /// `export._with_pictures`: the files this message carried, in order. Empty unless the caller asked for the
        /// pictures (`image_offset`), because binding them needs the images/ folder.
        pictures: Vec<PathBuf>,
    },
    Shared {
        text: String,
        /// A shared `!command` output carries attachments too: its number still counts for the messages after it
        /// (`export._with_pictures`).
        images: usize,
    },
    Assistant {
        text: String,
        partial: bool,
        ts: Value,
        /// `export._timeline` (0.2.1): the turn the reply belongs to.
        turn: Value,
    },
    Reasoning {
        text: String,
        ts: Value,
    },
    Tool {
        kind: String,
        args: Map<String, Value>,
        result: Option<Map<String, Value>>,
        stopped: bool,
        /// `export._timeline` (0.2.1): when the tool call started (`ev.get("ts")`).
        called: Value,
    },
    Finish {
        summary: String,
        partial: bool,
        ts: Value,
    },
    Edit {
        you: bool,
        before: Value,
        after: Value,
        tokens_before: Value,
        tokens_after_est: Value,
        images_before: Value,
        images_after: Value,
        viewed: Option<Value>,
    },
    Compaction {
        failed: bool,
        tokens_before: Value,
        estimated_tokens_after: Value,
        error: Value,
        archive: Value,
        fallback: bool,
    },
    Interrupt {
        ts: Value,
    },
    Changes {
        files: Value,
        commit: Value,
        to: Value,
    },
    Refusal {
        details: Value,
    },
    /// `turn_resume` (0.2.1): the model resumed a failed request.
    TurnResume {
        ts: Value,
    },
    TurnEnd {
        turn: Value,
        status: Value,
        summary: String,
        ts: Value,
    },
    Step {
        model: Value,
        input_tokens: Value,
        cached_tokens: Value,
        output_tokens: Value,
    },
}

/// `export._timeline`'s output: rendered entries with the rewind markers still among them.
///
/// A rewind has to be applied *after* the pictures are bound (`export.timeline` binds them first): the message it
/// takes back still counts for the numbering, or the attachments of every message after it would shift.
#[allow(clippy::large_enum_variant)] // a page timeline holds a few hundred of these; boxing would only add indirection
enum Folded {
    Entry(TimelineEntry),
    /// `export._timeline`: `{"kind": "rewind", "users": n}`.
    Rewind {
        users: i64,
    },
}

/// `export.timeline`: the entries a rewind (Esc Esc) left behind.
pub fn timeline(dir: &Path) -> Vec<TimelineEntry> {
    timeline_full(dir, None, 0, None)
}

/// `export.timeline(d, events, first)`: the timeline fold over a slice of journal records, with the person's
/// message numbering starting at *first*. Only old clipped entries read `transcript.json`, lazily.
pub fn timeline_with(dir: &Path, events: &[Value], first: usize) -> Vec<TimelineEntry> {
    timeline_full(dir, Some(events), first, None)
}

/// `export.timeline(d, events, first, image_offset)`: with an *image_offset* (the number of images before this page)
/// each message also carries the files it attached.
pub fn timeline_full(
    dir: &Path,
    events: Option<&[Value]>,
    first: usize,
    image_offset: Option<usize>,
) -> Vec<TimelineEntry> {
    let owned;
    let events: &[Value] = match events {
        Some(events) => events,
        None => {
            owned = journal(dir);
            &owned
        }
    };
    let folded = fold_timeline(dir, events);
    let folded = match image_offset {
        Some(offset) => with_pictures(dir, folded, offset),
        None => folded,
    };
    after_rewinds_entries(folded, first)
}

/// `export.after_rewinds(entries, first)` over raw journal records: the same turn boundaries applied to the
/// journal itself, which is what `session.export_markdown` reads.
///
/// A message the person rewound (Esc Esc) is gone from the conversation, so it is gone from the export too.
pub fn after_rewinds(events: &[Value], first: usize) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut starts: Vec<usize> = Vec::new();
    for event in events {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or_default();
        if kind == "rewind" {
            let n = (int_or_zero(event.get("users")) - first as i64).max(0) as usize;
            if n < starts.len() {
                out.truncate(starts[n]);
                starts.truncate(n);
            }
            continue;
        }
        if kind == "user" && !py_truthy(event.get("queued")) && !py_truthy(event.get("context_only")) {
            starts.push(out.len());
        }
        out.push(event.clone());
    }
    out
}

/// `export.after_rewinds(entries, first)` over the folded entries: everything from the n-th message the person
/// sent on is taken back, and the markers themselves are dropped.
///
/// A rewind naming more messages than this page holds takes nothing back (0.2.0); it used to empty the page.
fn after_rewinds_entries(entries: Vec<Folded>, first: usize) -> Vec<TimelineEntry> {
    let mut out: Vec<TimelineEntry> = Vec::new();
    let mut starts: Vec<usize> = Vec::new();
    for item in entries {
        match item {
            Folded::Rewind { users } => {
                let n = (users - first as i64).max(0) as usize;
                if n < starts.len() {
                    out.truncate(starts[n]);
                    starts.truncate(n);
                }
            }
            Folded::Entry(entry) => {
                if matches!(&entry, TimelineEntry::User { queued: false, .. }) {
                    starts.push(out.len());
                }
                out.push(entry);
            }
        }
    }
    out
}

/// `export._with_pictures`: bind each message to the files it attached, by number.
///
/// A rewind keeps the original files, so the files are matched by number before the rewound messages are dropped;
/// and a missing file must not shift another message's attachment into its place, which is why the count advances
/// by what the message *said* it had.
fn with_pictures(dir: &Path, entries: Vec<Folded>, image_offset: usize) -> Vec<Folded> {
    let mut images: std::collections::BTreeMap<usize, PathBuf> = std::collections::BTreeMap::new();
    for path in stored_images(dir) {
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if stem.is_empty() || !stem.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if let Ok(number) = stem.parse::<usize>() {
            images.insert(number, path);
        }
    }
    let mut number = image_offset + 1;
    entries
        .into_iter()
        .map(|item| match item {
            Folded::Entry(TimelineEntry::User {
                text,
                queued,
                images: count,
                ts,
                ..
            }) => {
                let end = number + count;
                let pictures: Vec<PathBuf> = (number..end).filter_map(|at| images.get(&at).cloned()).collect();
                number = end;
                Folded::Entry(TimelineEntry::User {
                    text,
                    queued,
                    images: count,
                    ts,
                    pictures,
                })
            }
            Folded::Entry(TimelineEntry::Shared { text, images: count }) => {
                number += count;
                Folded::Entry(TimelineEntry::Shared { text, images: count })
            }
            other => other,
        })
        .collect()
}

/// `export._timeline`: the journal (or any slice of it) folded into the entries an interface renders.
fn fold_timeline(dir: &Path, events: &[Value]) -> Vec<Folded> {
    let mut known: Option<Map<String, Value>> = None;
    let mut out: Vec<Folded> = Vec::new();
    let mut pending: Option<TimelineEntry> = None;
    for event in events {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or_default();
        // `export.timeline`: a tool call that never got a result is emitted before whatever ends the turn.
        if matches!(kind, "user" | "interrupt" | "assistant" | "rewind") && pending.is_some() {
            if let Some(mut entry) = pending.take() {
                if let TimelineEntry::Tool { stopped, .. } = &mut entry {
                    *stopped = kind == "interrupt";
                }
                out.push(Folded::Entry(entry));
            }
        }
        match kind {
            "user" => {
                let body = py_str_or(event.get("text"), "");
                let images = int_or_zero(event.get("images")).max(0) as usize;
                if py_truthy(event.get("context_only")) {
                    out.push(Folded::Entry(TimelineEntry::Shared { text: body, images }));
                } else {
                    out.push(Folded::Entry(TimelineEntry::User {
                        text: user_text(&body),
                        queued: py_truthy(event.get("queued")),
                        images,
                        ts: event.get("ts").cloned().unwrap_or(Value::Null),
                        pictures: Vec::new(),
                    }));
                }
            }
            "assistant" => {
                let body = py_str_or(event.get("text"), "");
                let ts = event.get("ts").cloned().unwrap_or(Value::Null);
                let turn = event.get("turn").cloned().unwrap_or(Value::Null);
                let mut whole = None;
                if body.chars().count() == OLD_TEXT_CUT {
                    if known.is_none() {
                        known = Some(known_calls(dir));
                    }
                    whole = known
                        .as_ref()
                        .and_then(|calls| calls.get(&format!("text:{body}")))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                // `export.timeline`: an old reply cut at 4000 characters is replaced by the transcript's copy.
                out.push(Folded::Entry(match whole {
                    Some(whole) => TimelineEntry::Assistant {
                        text: whole,
                        partial: false,
                        ts,
                        turn,
                    },
                    None => TimelineEntry::Assistant {
                        text: body.clone(),
                        partial: body.chars().count() == OLD_TEXT_CUT,
                        ts,
                        turn,
                    },
                }));
            }
            "tool_call" => {
                // `export.timeline`: a previous call is emitted before this one starts.
                if let Some(entry) = pending.take() {
                    out.push(Folded::Entry(entry));
                }
                let tool = py_str_required(event.get("tool"));
                let raw_args = py_str_or(event.get("args"), "");
                if raw_args.chars().count() == 3000 && known.is_none() {
                    known = Some(known_calls(dir));
                }
                let empty = Map::new();
                let args = tool_args(&raw_args, known.as_ref().unwrap_or(&empty));
                if tool == "finish" {
                    out.push(Folded::Entry(TimelineEntry::Finish {
                        summary: py_str_or(args.get("summary"), ""),
                        partial: py_truthy(args.get("_partial")),
                        ts: event.get("ts").cloned().unwrap_or(Value::Null),
                    }));
                } else {
                    pending = Some(TimelineEntry::Tool {
                        kind: tool,
                        args,
                        result: None,
                        stopped: false,
                        called: event.get("ts").cloned().unwrap_or(Value::Null),
                    });
                }
            }
            "tool_result" => {
                let tool = py_str_required(event.get("tool"));
                if let Some(TimelineEntry::Tool { kind, result, .. }) = pending.as_mut() {
                    if kind == &tool {
                        *result = event.as_object().cloned();
                        if let Some(entry) = pending.take() {
                            out.push(Folded::Entry(entry));
                        }
                    }
                }
            }
            "transcript_edit" => {
                let viewed = event.get("viewed").cloned().filter(|value| py_truthy(Some(value)));
                out.push(Folded::Entry(TimelineEntry::Edit {
                    you: event.get("when").and_then(Value::as_str) == Some("between turns"),
                    before: event.get("items_before").cloned().unwrap_or(Value::Null),
                    after: event.get("items_after").cloned().unwrap_or(Value::Null),
                    tokens_before: event.get("tokens_before").cloned().unwrap_or(Value::Null),
                    tokens_after_est: event.get("tokens_after_est").cloned().unwrap_or(Value::Null),
                    images_before: event.get("images_before").cloned().unwrap_or(Value::Null),
                    images_after: event.get("images_after").cloned().unwrap_or(Value::Null),
                    viewed,
                }));
            }
            "compaction" | "compaction_failed" => out.push(Folded::Entry(TimelineEntry::Compaction {
                failed: kind == "compaction_failed",
                tokens_before: event.get("tokens_before").cloned().unwrap_or(Value::Null),
                estimated_tokens_after: event.get("estimated_tokens_after").cloned().unwrap_or(Value::Null),
                error: event.get("error").cloned().unwrap_or(Value::Null),
                archive: event.get("archive").cloned().unwrap_or(Value::Null),
                fallback: py_truthy(event.get("fallback")),
            })),
            "interrupt" => out.push(Folded::Entry(TimelineEntry::Interrupt {
                ts: event.get("ts").cloned().unwrap_or(Value::Null),
            })),
            "reasoning" => out.push(Folded::Entry(TimelineEntry::Reasoning {
                text: py_str_or(event.get("text"), ""),
                ts: event.get("ts").cloned().unwrap_or(Value::Null),
            })),
            "changes" => out.push(Folded::Entry(TimelineEntry::Changes {
                files: event
                    .get("files")
                    .cloned()
                    .filter(|value| py_truthy(Some(value)))
                    .unwrap_or_else(|| Value::Array(Vec::new())),
                commit: event.get("commit").cloned().unwrap_or(Value::Null),
                to: event.get("to").cloned().unwrap_or(Value::Null),
            })),
            "refusal" => out.push(Folded::Entry(TimelineEntry::Refusal {
                details: event.get("details").cloned().unwrap_or(Value::Null),
            })),
            "turn_resume" => out.push(Folded::Entry(TimelineEntry::TurnResume {
                ts: event.get("ts").cloned().unwrap_or(Value::Null),
            })),
            "turn_end" => out.push(Folded::Entry(TimelineEntry::TurnEnd {
                turn: event.get("turn").cloned().unwrap_or(Value::Null),
                status: event.get("status").cloned().unwrap_or(Value::Null),
                summary: py_str_or(event.get("summary"), ""),
                ts: event.get("ts").cloned().unwrap_or(Value::Null),
            })),
            "model_call" => out.push(Folded::Entry(TimelineEntry::Step {
                model: event.get("model").cloned().unwrap_or(Value::Null),
                input_tokens: event.get("input_tokens").cloned().unwrap_or(Value::Null),
                cached_tokens: event.get("cached_tokens").cloned().unwrap_or(Value::Null),
                output_tokens: event.get("output_tokens").cloned().unwrap_or(Value::Null),
            })),
            "rewind" => out.push(Folded::Rewind {
                users: int_or_zero(event.get("users")).max(0),
            }),
            _ => {}
        }
    }
    if let Some(entry) = pending {
        out.push(Folded::Entry(entry));
    }
    out
}

/// `export.timeline`: the command's full output from its file, without the `$ command` line.
pub fn bash_output(args: &Map<String, Value>, result: Option<&Map<String, Value>>) -> String {
    let path = result.map_or_else(String::new, |map| text(map.get("output")));
    read_bash_output(&path, args)
}

/// [`bash_output`] for an export: the event's `output` path is only read when it lies inside the session's
/// `images/`, `log/` folder or working folder (`readable_in_session`); otherwise the path itself is shown.
pub(crate) fn bash_output_in_session(
    dir: &Path,
    cwd: &str,
    args: &Map<String, Value>,
    result: Option<&Map<String, Value>>,
) -> String {
    let path = result.map_or_else(String::new, |map| text(map.get("output")));
    if path.is_empty() {
        return String::new();
    }
    if !readable_in_session(Path::new(&path), dir, cwd) {
        return path;
    }
    read_bash_output(&path, args)
}

fn read_bash_output(path: &str, args: &Map<String, Value>) -> String {
    let Some(body) = read_text_universal(Path::new(path)) else {
        return String::new();
    };
    if let Some(command) = args.get("command").and_then(Value::as_str) {
        let prefix = format!("$ {command}\n");
        if let Some(rest) = body.strip_prefix(&prefix) {
            return rest.to_string();
        }
    }
    // `export.bash_output`: no `$ ` prefix (an old log) still drops the first line, which held the command.
    body.split_once('\n').map_or(body.clone(), |(_, rest)| rest.to_string())
}

/// Python's `Path.read_text(encoding="utf-8", errors="replace")`: newline translation included (`\r\n` → `\n`).
pub(crate) fn read_text_universal(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// `export.stored_images`: the images kept with a session, in the order the person sent them.
pub fn stored_images(dir: &Path) -> Vec<PathBuf> {
    let folder = dir.join("images");
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|entry| entry.path()).collect();
    paths.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    paths
}

// ---------------------------------------------------------------------------------------------------------------
// The notes the terminal interface writes, reproduced here because the export prints them.

/// `ui.NOT_VERBS`: what a compaction did, in tokens.
pub fn compaction_note(
    tokens_before: Option<&Value>,
    estimated_after: Option<&Value>,
    error: Option<&Value>,
) -> String {
    compaction_note_with(tokens_before, estimated_after, error, false)
}

/// [`compaction_note`] with 0.1.5's `fallback` flag: an opted-out compaction at the window's edge says why it ran.
pub fn compaction_note_with(
    tokens_before: Option<&Value>,
    estimated_after: Option<&Value>,
    error: Option<&Value>,
    fallback: bool,
) -> String {
    if py_truthy(error) {
        return format!(
            "Context compaction skipped: {}",
            py_str_value(error.unwrap_or(&Value::Null))
        );
    }
    let head = if fallback {
        "Context nearly full, compacted as a fallback"
    } else {
        "Context compacted"
    };
    format!(
        "{head}: {} → ~{} tokens; original transcript archived",
        thousands(int_or_zero(tokens_before)),
        thousands(int_or_zero(estimated_after))
    )
}

/// `ui.size_text`: a count in M/K, as the terminal prints it.
pub fn kfmt(value: f64) -> String {
    if value >= 1e6 {
        format!("{:.1}M", value / 1e6)
    } else if value >= 1e3 {
        format!("{:.1}K", value / 1e3)
    } else {
        format!("{}", value as i64)
    }
}

/// `ui.kfmt`: what a context edit did, in tokens or in items.
pub fn edit_note(
    tokens_before: Option<&Value>,
    tokens_after_est: Option<&Value>,
    before: Option<&Value>,
    after: Option<&Value>,
    images_before: Option<&Value>,
    images_after: Option<&Value>,
) -> String {
    let start = int_or_zero(tokens_before);
    let end = tokens_after_est.filter(|value| !value.is_null());
    let mut note = if start != 0 && end.is_some() {
        let end = py_float(end);
        let percent = 100.0 * (end - start as f64) / start as f64;
        format!("{} → ≈{} tokens ({percent:+.0}%)", kfmt(start as f64), kfmt(end))
    } else {
        format!("{} → {} items", py_str_required(before), py_str_required(after))
    };
    let images = int_or_zero(images_after) - int_or_zero(images_before);
    if images != 0 {
        note.push_str(&format!(
            " · {images:+} image{}",
            if images.unsigned_abs() != 1 { "s" } else { "" }
        ));
    }
    note
}

/// `ui.edit_note`: the images a model put into its context, as sizes or kilobytes.
pub fn viewed_note(viewed: &Value) -> String {
    let items: Vec<&Value> = viewed.as_array().map(|list| list.iter().collect()).unwrap_or_default();
    let mut sizes: Vec<String> = Vec::new();
    for item in &items {
        let width = int_or_zero(item.get("w"));
        if width != 0 {
            sizes.push(format!("{}×{}", width, int_or_zero(item.get("h"))));
        } else {
            sizes.push(format!("{} KB", int_or_zero(item.get("kb"))));
        }
    }
    let mut shown: Vec<String> = sizes.iter().take(3).cloned().collect();
    if sizes.len() > 3 {
        shown.push(format!("+{}", sizes.len() - 3));
    }
    format!(
        "{} image{} · {}",
        items.len(),
        if items.len() != 1 { "s" } else { "" },
        shown.join(", ")
    )
}

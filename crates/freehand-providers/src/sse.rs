//! Server-sent events, parsed the way the Python runtime parses them.
//!
//! Upstream (`providers.iter_sse`, `providers.iter_sse`) reads the byte stream into lines and yields
//! `(event, data)` pairs, joining multi-line `data:` values with `"\n"`. Comments (`:`) and unknown fields are
//! skipped. The final partial event is flushed when the stream ends without a blank line.

/// One dispatched event: its optional `event:` name and its joined `data:` payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

impl SseEvent {
    pub fn new(event: Option<String>, data: impl Into<String>) -> Self {
        Self {
            event,
            data: data.into(),
        }
    }

    /// The event's `data` parsed as JSON, or `None` when it is not JSON.
    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_str(&self.data).ok()
    }
}

/// Parse a whole SSE body into its events.
///
/// A thin wrapper over [`Decoder`]: the streaming transport feeds bytes as they arrive and this feeds a whole body, so
/// the line/joining rules live in exactly one place.
///
/// Everything here mirrors `iter_sse` line by line:
///
/// * lines are split on `\n` only (`\r` alone is not a line boundary, which matches Python's file iteration);
/// * trailing `\r`/`\n` are stripped, and a blank line dispatches — but only when data was collected;
/// * a line starting with `:` is a comment and is skipped, and so is any field that is not `event`/`data`
///   (case-sensitively — `Event:` is ignored);
/// * `field: value` splits on the *first* colon and drops exactly one leading space from the value;
/// * the remainder after the loop is flushed, so a stream without a trailing blank line still yields its last event.
pub fn iter_sse(text: &str) -> Vec<SseEvent> {
    let mut decoder = Decoder::new();
    let mut events = decoder.push(text.as_bytes());
    events.extend(decoder.finish());
    events
}

/// The incremental half of the parser: bytes in as they arrive, complete events out.
///
/// One implementation for the whole body ([`iter_sse`]) and for the streaming transport (`send.rs`'s
/// `post_streaming`), which used to keep a `pending` buffer and its own `frame_end` scan. Frames end at a blank line
/// (`\n\n`, or `\r\n\r\n` when that comes first); whatever is left when the stream ends is flushed as a final frame,
/// because upstream's `if data:` after the loop still yields the last event even without its blank line.
pub struct Decoder {
    buffer: Vec<u8>,
    scanned: usize,
    overflow: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            scanned: 0,
            overflow: false,
        }
    }

    /// 单帧字节上限（M-3，2026-12-24）：超限后停止累积并置 overflow，由 `send.rs::post_streaming` 报错。
    pub fn overflow(&self) -> bool {
        self.overflow
    }

    /// Feed the bytes of one chunk and return the events it completed, in order.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        if self.overflow {
            return Vec::new();
        }
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        loop {
            let (frame, resume) = scan_frame(&self.buffer, self.scanned);
            match frame {
                Some((end, separator)) => {
                    if end > MAX_FRAME_BYTES {
                        self.overflow = true;
                        self.buffer.clear();
                        self.scanned = 0;
                        break;
                    }
                    // 每行都做 U+FFFD 替换（上游 raw.decode("utf-8", "replace") 行为）。
                    let text = String::from_utf8_lossy(&self.buffer[..end]).into_owned();
                    events.extend(parse_lines(&text));
                    self.buffer.drain(..end + separator);
                    self.scanned = 0;
                }
                None => {
                    self.scanned = resume;
                    if self.buffer.len() > MAX_FRAME_BYTES {
                        self.overflow = true;
                        self.buffer.clear();
                        self.scanned = 0;
                    }
                    break;
                }
            }
        }
        events
    }

    /// The end of the stream: flush a final frame that arrived without its blank line.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        if self.buffer.is_empty() || self.overflow {
            return Vec::new();
        }
        let buffered = std::mem::take(&mut self.buffer);
        self.scanned = 0;
        parse_lines(&String::from_utf8_lossy(&buffered))
    }

    /// Whether everything fed so far has been dispatched (a diagnostic for the tail-flush tests).
    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }
}

/// 单帧上限（M-3）：超限置 overflow 并由 `send.rs::post_streaming` 转成 `ModelError`。
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// 从 `from`（某行首）扫描空行结束的帧：`(frame, resume)`；`resume` 是下次可续扫的行首（已扫过的完整非空行不再重扫）。
fn scan_frame(buffer: &[u8], from: usize) -> (Option<(usize, usize)>, usize) {
    let mut line_start = from.min(buffer.len());
    while let Some(offset) = buffer[line_start..].iter().position(|byte| *byte == b'\n') {
        let line_end = line_start + offset + 1;
        let line = &buffer[line_start..line_end];
        let content = if line.ends_with(b"\r\n") {
            &line[..line.len() - 2]
        } else {
            &line[..line.len() - 1]
        };
        if content.is_empty() {
            return (Some((line_start, line_end - line_start)), 0);
        }
        line_start = line_end;
    }
    (None, line_start)
}

/// The line and joining rules, over one frame (or a whole body) of text.
fn parse_lines(text: &str) -> Vec<SseEvent> {
    // A leading UTF-8 BOM is **not** stripped: upstream's `iter_sse`/`read_stream` keep it, so the first field
    // name becomes "\u{feff}event"/"\u{feff}data" and that field is ignored like any unknown field. We match
    // upstream (2026-12-15 decision: strict alignment; the earlier BOM-stripping deviation is gone).
    let mut events = Vec::new();
    let mut event: Option<String> = None;
    let mut data: Vec<String> = Vec::new();

    for raw in text.split('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);

        if line.is_empty() {
            if !data.is_empty() {
                events.push(SseEvent::new(event.take(), data.join("\n")));
            }
            event = None;
            data.clear();
            continue;
        }

        if line.starts_with(':') {
            continue;
        }

        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value),
            // `partition(":")` on a line without one gives the whole line and an empty value.
            None => (line, ""),
        };
        // Only a single leading space is part of the protocol; any further spaces are data.
        let value = value.strip_prefix(' ').unwrap_or(value);

        match field {
            "event" => event = Some(value.to_string()),
            "data" => data.push(value.to_string()),
            _ => {}
        }
    }

    if !data.is_empty() {
        events.push(SseEvent::new(event.take(), data.join("\n")));
    }

    events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_simple_event_is_one_pair() {
        let events = iter_sse("event: response.output_text.delta\ndata: {\"delta\":\"hi\"}\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("response.output_text.delta"));
        assert_eq!(events[0].json().unwrap()["delta"], "hi");
    }

    #[test]
    fn multi_line_data_joins_with_newlines() {
        let events = iter_sse("event: x\ndata: a\ndata: b\ndata: c\n\n");
        assert_eq!(events, vec![SseEvent::new(Some("x".to_string()), "a\nb\nc")]);
    }

    #[test]
    fn comments_are_ignored() {
        let events = iter_sse(": keep-alive\n:retry: 10\nevent: x\n: another\ndata: v\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("x"));
        assert_eq!(events[0].data, "v");
    }

    #[test]
    fn an_event_without_data_is_not_dispatched() {
        assert!(iter_sse("event: ping\n\n").is_empty());
        assert!(iter_sse(": only a comment\n\n").is_empty());
        assert!(iter_sse("id: 7\nretry: 100\n\n").is_empty());
        assert!(iter_sse("").is_empty());
    }

    #[test]
    fn the_trailing_unterminated_event_is_flushed() {
        // No blank line at the end: upstream's `if data:` after the loop still yields it.
        let events = iter_sse("event: x\ndata: last");
        assert_eq!(events, vec![SseEvent::new(Some("x".to_string()), "last")]);
    }

    #[test]
    fn a_trailing_newline_does_not_duplicate_the_last_event() {
        assert_eq!(iter_sse("data: x\n").len(), 1);
        assert_eq!(iter_sse("data: x\n\n").len(), 1);
        assert_eq!(iter_sse("data: x\n\n\n").len(), 1);
    }

    #[test]
    fn a_blank_line_resets_the_event_name() {
        let events = iter_sse("event: a\ndata: 1\n\ndata: 2\n\n");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], SseEvent::new(Some("a".to_string()), "1"));
        assert_eq!(events[1], SseEvent::new(None, "2"));
    }

    #[test]
    fn exactly_one_optional_space_after_the_colon_is_dropped() {
        let events = iter_sse("data:  two spaces\ndata:one space?\ndata:\n\n");
        assert_eq!(events.len(), 1);
        // `data:  two` → " two", `data:one` → "one", `data:` → "".
        assert_eq!(events[0].data, " two spaces\none space?\n");
    }

    #[test]
    fn field_names_are_case_sensitive() {
        let events = iter_sse("Event: x\nData: v\ndata: ok\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, None);
        assert_eq!(events[0].data, "ok");
    }

    #[test]
    fn a_line_without_a_colon_is_a_field_with_an_empty_value() {
        // `data` alone appends "", which still counts as collected data and is dispatched.
        let events = iter_sse("data\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "");
        assert_eq!(events[0].event, None);
    }

    #[test]
    fn only_lf_splits_lines_so_a_lone_cr_stays_in_the_value() {
        let events = iter_sse("data: a\r\ndata: b\rdata: c\r\n\n");
        assert_eq!(events.len(), 1);
        // CRLF strips both bytes; the lone CR inside the second line is data, not a line break.
        assert_eq!(events[0].data, "a\nb\rdata: c");
    }

    #[test]
    fn a_json_payload_survives_multi_line_joining_untouched() {
        // JSON treats the joined `\n` as whitespace, so the reassembled body is still parseable.
        let events = iter_sse("data: {\"a\": 1,\ndata: \"b\": 2}\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "{\"a\": 1,\n\"b\": 2}");
        let parsed = events[0].json().expect("joined text is valid JSON");
        assert_eq!(parsed["a"], 1);
        assert_eq!(parsed["b"], 2);
    }

    #[test]
    fn a_leading_bom_makes_the_first_field_name_unknown_like_upstream() {
        // Upstream does not strip a leading BOM: the first field name becomes "\u{feff}event", is ignored as an
        // unknown field, and the first event therefore carries no event name. We reproduce that exactly so a
        // BOM-prefixed stream yields the same events as Python's `iter_sse`.
        let events = iter_sse("\u{feff}event: ping\ndata: {}\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, None);
        assert_eq!(events[0].data, "{}");
    }

    /// The streaming decoder is the whole-body parser, split at chunk boundaries: every split of every body must
    /// produce the same sequence. This is the property the old `pending` + `frame_end` duplicate did not have a test
    /// for, and it is exactly where a chunk boundary can lose the tail frame.
    #[test]
    fn every_chunk_boundary_produces_the_same_sequence() {
        let bodies = [
            "",
            "data: x\n",
            "data: x\n\n",
            "event: a\ndata: 1\n\nevent: b\ndata: 2\n\n",
            "data: {\"s\":\"héllo → ok\"}\n\n",
            "event: x\ndata: last",
            ": keep-alive\n\nevent: y\ndata: v\r\n\r\n",
            "\u{feff}event: ping\ndata: {}\n\n",
            "data:  two spaces\ndata:\n\n",
        ];
        for body in bodies {
            let expected = iter_sse(body);
            for split in 0..=body.len() {
                let mut decoder = Decoder::new();
                let bytes = body.as_bytes();
                let mut got = decoder.push(&bytes[..split]);
                got.extend(decoder.push(&bytes[split..]));
                got.extend(decoder.finish());
                assert!(decoder.is_empty());
                assert_eq!(got, expected, "split at {split} of {body:?}");
            }
        }
    }

    #[test]
    fn mixed_blank_line_endings_end_a_frame_without_waiting_for_the_next_frame() {
        let mut decoder = Decoder::new();
        let events = decoder.push(b"event: a\r\ndata: 1\r\n\n");
        assert_eq!(events, vec![SseEvent::new(Some("a".to_string()), "1")]);
        assert!(decoder.is_empty(), "the blank line is consumed with the frame");
        let events = decoder.push(b"event: b\ndata: 2\n\r\n");
        assert_eq!(events, vec![SseEvent::new(Some("b".to_string()), "2")]);
        assert!(decoder.is_empty());
        // 逐字节喂入也必须在空行到达时立即产出，而不是等 EOF。
        let mut bytewise = Decoder::new();
        let mut seen = Vec::new();
        for byte in b"event: c\r\ndata: 3\r\n\n" {
            seen.extend(bytewise.push(std::slice::from_ref(byte)));
        }
        assert_eq!(seen, vec![SseEvent::new(Some("c".to_string()), "3")]);
        assert!(bytewise.is_empty());
    }
}

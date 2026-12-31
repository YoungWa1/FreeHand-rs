//! Bounded reads and the shared helpers of the MCP client (`mcp.rs`).
//!
//! A server is not trusted: every line it writes (stdout, stderr, an HTTP event stream) is read through a bounded
//! reader, the channels between its reader threads and the caller are bounded, and a request waits inside one total
//! deadline instead of granting a fresh timeout to every notification.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStderr, ChildStdout, Stdio as ProcStdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{McpError, StreamItem, ERROR_TAIL_CHARS, ERROR_TAIL_LINES};

/// Largest single line accepted from a stdio pipe or an HTTP event stream (8 MiB).
pub(super) const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Largest total number of bytes read from one stdio stream (256 MiB).
pub(super) const MAX_STREAM_BYTES: usize = 256 * 1024 * 1024;
/// Largest SSE event accepted before it is dispatched (8 MiB).
pub(super) const MAX_SSE_BYTES: usize = 8 * 1024 * 1024;
/// Capacity of the per-stream channels; a sender that finds it full stops the stream instead of blocking.
pub(super) const CHANNEL_CAPACITY: usize = 1024;

/// Python's `{timeout:g}` for the messages `mcp.py` builds, so `120` does not become `120.0`.
pub(super) fn format_seconds(timeout: Duration) -> String {
    let seconds = timeout.as_secs_f64();
    let text = format!("{seconds}");
    text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
}

/// The last `limit` characters, never splitting a UTF-8 sequence (upstream slices the string's tail).
pub(super) fn tail_chars(text: &str, limit: usize) -> String {
    let mut chars: Vec<char> = text.chars().rev().take(limit).collect();
    chars.reverse();
    chars.into_iter().collect()
}

pub(super) fn push_tail(errors: &Arc<Mutex<VecDeque<String>>>, line: String) {
    if let Ok(mut errors) = errors.lock() {
        errors.push_back(line);
        while errors.len() > ERROR_TAIL_LINES {
            errors.pop_front();
        }
    }
}

pub(super) fn said_of(errors: &Arc<Mutex<VecDeque<String>>>) -> String {
    let tail = match errors.lock() {
        Ok(errors) => errors.iter().cloned().collect::<Vec<_>>().join("\n"),
        Err(_) => String::new(),
    };
    let tail = tail.trim();
    if tail.is_empty() {
        String::new()
    } else {
        format!("; it said:\n{}", tail_chars(tail, ERROR_TAIL_CHARS))
    }
}

pub(super) fn wait_child(child: &mut Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Kill the whole process group: `taskkill /F /T` on Windows, a negative-`kill` on Unix.
///
/// This is the fix for the leaked-process finding. `Child::kill` only reaches the direct child, so a server that
/// spawned its own worker (or a shell wrapping one) would leave it running.
pub(super) fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let text = pid.to_string();
        let _ = freehand_core::win::command("taskkill")
            .args(["/F", "/T", "/PID", text.as_str()])
            .stdout(ProcStdio::null())
            .stderr(ProcStdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        // `process_group(0)` made the child the leader of a group carrying its pid, so a negative pid is the tree.
        let _ = freehand_core::win::command("sh")
            .arg("-c")
            .arg(format!("kill -KILL -{pid} 2>/dev/null"))
            .stdout(ProcStdio::null())
            .stderr(ProcStdio::null())
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}

/// Read one LF-terminated line into `out`, refusing a line longer than `limit` bytes without growing past it.
///
/// `Ok(Some(n))` is a line of `n` bytes (a final line without LF counts), `Ok(None)` is end of stream and
/// `Err(())` means the next line exceeded `limit`; the caller ends the stream on either error.
fn read_line_bounded<R: BufRead>(reader: &mut R, out: &mut Vec<u8>, limit: usize) -> Result<Option<usize>, ()> {
    out.clear();
    loop {
        let available = match reader.fill_buf() {
            Ok(buffer) => buffer,
            Err(_) => return Ok(None),
        };
        if available.is_empty() {
            return Ok((!out.is_empty()).then_some(out.len()));
        }
        let take = available
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(available.len(), |index| index + 1);
        if out.len().saturating_add(take) > limit {
            return Err(());
        }
        out.extend_from_slice(&available[..take]);
        reader.consume(take);
        if out.last() == Some(&b'\n') {
            return Ok(Some(out.len()));
        }
    }
}

/// Offer one item to a bounded channel without blocking; `false` means the stream should end.
fn offer<T>(sender: &SyncSender<T>, item: T) -> bool {
    match sender.try_send(item) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
    }
}

/// Deliver a marker that must arrive (an error, the end-of-stream marker), retrying briefly if the channel is full.
fn deliver<T>(sender: &SyncSender<T>, mut item: T) -> bool {
    for _ in 0..100 {
        match sender.try_send(item) {
            Ok(()) => return true,
            Err(TrySendError::Full(returned)) => {
                item = returned;
                thread::sleep(Duration::from_millis(10));
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
    false
}

pub(super) fn read_messages(
    stdout: ChildStdout,
    sender: SyncSender<Option<Result<Value, McpError>>>,
    errors: Arc<Mutex<VecDeque<String>>>,
) {
    let mut reader = BufReader::new(stdout);
    let mut buffer = Vec::new();
    let mut total: usize = 0;
    let mut protocol_error: Option<String> = None;
    loop {
        match read_line_bounded(&mut reader, &mut buffer, MAX_LINE_BYTES) {
            Ok(Some(read)) => {
                total = total.saturating_add(read);
                if total > MAX_STREAM_BYTES {
                    protocol_error = Some(format!("the server's output exceeded {MAX_STREAM_BYTES} bytes"));
                    break;
                }
            }
            Ok(None) => break,
            Err(()) => {
                protocol_error = Some(format!("a server message line exceeded {MAX_LINE_BYTES} bytes"));
                break;
            }
        }
        let line = String::from_utf8_lossy(&buffer).trim().to_string();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(&line) {
            // `mcp.Stdio._read`: only a JSON *object* is a message; valid JSON of any other shape goes to the errors,
            // exactly like a line that is not JSON at all.
            Ok(message) if message.is_object() => match sender.try_send(Some(Ok(message))) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    protocol_error = Some("the server sent too many messages without being read".to_string());
                    break;
                }
                Err(TrySendError::Disconnected(_)) => return,
            },
            Ok(_) | Err(_) => push_tail(&errors, line),
        }
    }
    if let Some(text) = protocol_error {
        push_tail(&errors, text.clone());
        let _ = deliver(&sender, Some(Err(McpError::Protocol(text))));
    }
    let _ = deliver(&sender, None);
}

pub(super) fn read_stderr(stderr: ChildStderr, errors: Arc<Mutex<VecDeque<String>>>) {
    let mut reader = BufReader::new(stderr);
    let mut buffer = Vec::new();
    let mut total: usize = 0;
    loop {
        match read_line_bounded(&mut reader, &mut buffer, MAX_LINE_BYTES) {
            Ok(Some(read)) => {
                total = total.saturating_add(read);
                if total > MAX_STREAM_BYTES {
                    push_tail(
                        &errors,
                        format!("the server's error output exceeded {MAX_STREAM_BYTES} bytes"),
                    );
                    break;
                }
            }
            Ok(None) => break,
            Err(()) => {
                push_tail(&errors, format!("a server error line exceeded {MAX_LINE_BYTES} bytes"));
                break;
            }
        }
        push_tail(&errors, String::from_utf8_lossy(&buffer).trim_end().to_string());
    }
}

/// Read `data:` lines until the reply we are waiting for shows up, then stop — do not wait for the stream to close.
///
/// Every line is bounded, and so is the total size of the `data:` payload accumulated for one event; an overlong
/// line or event ends the stream with [`McpError::Protocol`].
pub(super) fn stream_events(
    response: impl Read,
    expected: Option<&Value>,
    stop: &AtomicBool,
    sender: &SyncSender<StreamItem>,
) -> Result<(), McpError> {
    let mut reader = BufReader::new(response);
    let mut line = Vec::new();
    let mut data: Vec<String> = Vec::new();
    let mut data_bytes: usize = 0;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        match read_line_bounded(&mut reader, &mut line, MAX_LINE_BYTES) {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(()) => {
                return Err(McpError::Protocol(format!(
                    "an event-stream line exceeded {MAX_LINE_BYTES} bytes"
                )))
            }
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(&['\r', '\n'][..]);
        if let Some(rest) = text.strip_prefix("data:") {
            let part = rest.trim_start();
            data_bytes = data_bytes.saturating_add(part.len() + 1);
            if data_bytes > MAX_SSE_BYTES {
                return Err(McpError::Protocol(format!(
                    "an event-stream event exceeded {MAX_SSE_BYTES} bytes"
                )));
            }
            data.push(part.to_string());
        } else if text.is_empty() && !data.is_empty() {
            let matched = dispatch(&data.join("\n"), expected, sender);
            data.clear();
            data_bytes = 0;
            if matched {
                // The reply is in hand: the connection can be dropped mid-stream (`A-M8-05`).
                return Ok(());
            }
        }
    }
    if !data.is_empty() {
        let _ = dispatch(&data.join("\n"), expected, sender);
    }
    Ok(())
}

/// Parse one SSE payload (a message or a batch) and hand every object over. Returns true when it held our reply.
pub(super) fn dispatch(text: &str, expected: Option<&Value>, sender: &SyncSender<StreamItem>) -> bool {
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let messages: Vec<&Value> = match &parsed {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let mut matched = false;
    for message in messages {
        if !message.is_object() {
            continue;
        }
        matched = matched || is_reply(message, expected);
        if !offer(sender, StreamItem::Message(message.clone())) {
            return true;
        }
    }
    matched
}

/// A reply is an object without `method` whose `id` is the one we sent. Server requests/notifications do not count.
fn is_reply(message: &Value, expected: Option<&Value>) -> bool {
    match expected {
        Some(expected) => message.get("method").is_none() && message.get("id") == Some(expected),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    #[test]
    fn a_line_over_the_limit_is_refused_without_buffering_it() {
        let mut out = Vec::new();
        let limit = 32;
        let mut long = vec![b'a'; limit + 1];
        long.push(b'\n');
        let mut reader = BufReader::new(Cursor::new(long));
        assert!(read_line_bounded(&mut reader, &mut out, limit).is_err());
        assert!(out.len() <= limit, "the overflow buffer is bounded: {}", out.len());

        let exact = vec![b'b'; limit - 1];
        let mut exact_line = exact.clone();
        exact_line.push(b'\n');
        let mut reader = BufReader::new(Cursor::new(exact_line));
        assert_eq!(read_line_bounded(&mut reader, &mut out, limit), Ok(Some(limit)));
        assert_eq!(&out[..limit - 1], exact.as_slice());
    }

    #[test]
    fn an_event_stream_event_over_the_limit_is_refused() {
        let line = format!("data: {}\n", "a".repeat(1024));
        let repeated = line.repeat(MAX_SSE_BYTES / 1000 + 10);
        let (sender, _receiver) = mpsc::sync_channel(CHANNEL_CAPACITY);
        let stop = AtomicBool::new(false);
        let error = stream_events(Cursor::new(repeated), Some(&json!(1)), &stop, &sender)
            .expect_err("an overlong event is refused");
        assert!(matches!(error, McpError::Protocol(_)), "{error:?}");
        assert!(error.to_string().contains("event exceeded"), "{error}");
    }

    #[test]
    fn an_event_stream_line_over_the_limit_is_refused() {
        let mut body = String::from("data: ");
        body.push_str(&"a".repeat(MAX_LINE_BYTES + 16));
        body.push('\n');
        let (sender, _receiver) = mpsc::sync_channel(CHANNEL_CAPACITY);
        let stop = AtomicBool::new(false);
        let error =
            stream_events(Cursor::new(body), Some(&json!(1)), &stop, &sender).expect_err("an overlong line is refused");
        assert!(matches!(error, McpError::Protocol(_)), "{error:?}");
    }

    struct Spam {
        receives: Arc<AtomicUsize>,
    }

    impl super::super::Transport for Spam {
        fn send(&mut self, _message: &Value) -> Result<(), McpError> {
            Ok(())
        }

        fn receive(&mut self, _timeout: Duration) -> Result<Value, McpError> {
            self.receives.fetch_add(1, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(5));
            Ok(json!({"jsonrpc": "2.0", "method": "notifications/progress"}))
        }

        fn close(&mut self) {}
    }

    #[test]
    fn a_request_waiting_through_notifications_uses_one_total_deadline() {
        let receives = Arc::new(AtomicUsize::new(0));
        let mut client = super::super::Client {
            name: "spam".to_string(),
            timeout: Duration::from_millis(80),
            next_id: 0,
            transport: Box::new(Spam {
                receives: Arc::clone(&receives),
            }),
        };
        let started = Instant::now();
        let error = client
            .request("ping", None)
            .expect_err("notifications never answer the request");
        let elapsed = started.elapsed();
        assert!(matches!(error, McpError::Timeout { .. }), "{error:?}");
        assert!(elapsed >= Duration::from_millis(70), "{elapsed:?}");
        assert!(
            elapsed < Duration::from_secs(2),
            "the deadline is one budget, not one per notification: {elapsed:?}"
        );
        let count = receives.load(Ordering::SeqCst);
        assert!(
            count > 0 && count < 100,
            "the loop stops at the deadline (receives: {count})"
        );
    }
}

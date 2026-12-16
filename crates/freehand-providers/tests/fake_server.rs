//! A minimal fake HTTP server for transport tests: one scripted reply per connection, and the raw request bytes kept
//! for assertions.
//!
//! It is a hand-written HTTP/1.1 responder, not a framework: the tests care about the exact bytes on the wire (the
//! request line, the headers, the JSON body) and about a stream that stops mid-event, neither of which a normal
//! mock-server crate exposes.

#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// One chunk of the response body plus how long to wait before writing it.
#[derive(Debug, Clone)]
pub struct Segment {
    pub bytes: Vec<u8>,
    pub delay: Duration,
}

impl Segment {
    pub fn new(bytes: impl Into<Vec<u8>>, delay: Duration) -> Self {
        Self {
            bytes: bytes.into(),
            delay,
        }
    }
}

/// The reply one connection gets: status and headers, then body segments, optionally cut short.
#[derive(Debug, Clone)]
pub struct Script {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub segments: Vec<Segment>,
    /// Write only this many bytes of the whole response (head included) and then close, which is what a dropped
    /// connection looks like to the client.
    pub truncate_at: Option<usize>,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
            segments: Vec::new(),
            truncate_at: None,
        }
    }
}

impl Script {
    pub fn new() -> Self {
        Self::default()
    }

    /// A complete SSE reply, sent as one segment.
    pub fn sse(body: impl Into<String>) -> Self {
        Self::default().segment_body(body.into().into_bytes(), Duration::ZERO)
    }

    /// A plain JSON reply.
    pub fn json(body: impl Into<String>) -> Self {
        Self {
            headers: vec![("Content-Type".into(), "application/json".into())],
            ..Self::default()
        }
        .segment_body(body.into().into_bytes(), Duration::ZERO)
    }

    pub fn status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Append a body segment written after `delay`.
    pub fn segment_body(mut self, bytes: impl Into<Vec<u8>>, delay: Duration) -> Self {
        self.segments.push(Segment::new(bytes, delay));
        self
    }

    /// Write at most `n` bytes of the response, then close: a reply cut in half.
    pub fn truncate_at(mut self, n: usize) -> Self {
        self.truncate_at = Some(n);
        self
    }

    /// The body bytes the script would send in full.
    pub fn body(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for seg in &self.segments {
            out.extend_from_slice(&seg.bytes);
        }
        out
    }
}

/// A listening fake server. Dropping it stops accepting new connections.
pub struct FakeServer {
    addr: SocketAddr,
    url: String,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    accept: tokio::task::JoinHandle<()>,
}

impl FakeServer {
    /// Bind `127.0.0.1:0`, then serve `script` on every connection it accepts.
    pub async fn start(script: Script) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind 127.0.0.1:0");
        let addr = listener.local_addr().expect("local_addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let accept = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let script = script.clone();
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    serve(stream, script, log).await;
                });
            }
        });
        Self {
            addr,
            url: format!("http://{addr}"),
            requests,
            accept,
        }
    }

    /// The base URL, e.g. `http://127.0.0.1:41234`.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Every request received so far, as the raw bytes read off the socket (request line, headers, body).
    pub fn requests(&self) -> Vec<Vec<u8>> {
        self.requests.lock().unwrap().clone()
    }

    /// The `n`-th request decoded as text, `None` when fewer arrived or it is not UTF-8.
    pub fn request_text(&self, n: usize) -> Option<String> {
        self.requests().get(n).and_then(|b| String::from_utf8(b.clone()).ok())
    }

    /// Wait until at least `n` requests have been recorded, so a test does not race the accept task.
    pub async fn wait_for_requests(&self, n: usize, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if self.requests.lock().unwrap().len() >= n {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

/// Read one request, record it, then write the scripted reply.
async fn serve(mut stream: TcpStream, script: Script, log: Arc<Mutex<Vec<Vec<u8>>>>) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    loop {
        match stream.read(&mut tmp).await {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if request_complete(&buf) {
                    break;
                }
            }
            Err(_) => return,
        }
    }
    log.lock().unwrap().push(buf);

    let body = script.body();
    let mut head = format!("HTTP/1.1 {} {}\r\n", script.status, reason(script.status));
    for (name, value) in &script.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()));

    let limit = script.truncate_at.unwrap_or(usize::MAX);
    let mut written = 0usize;
    let head = head.into_bytes();
    written += write_capped(&mut stream, &head, written, limit).await;
    for seg in &script.segments {
        if written >= limit {
            break;
        }
        if !seg.delay.is_zero() {
            tokio::time::sleep(seg.delay).await;
        }
        written += write_capped(&mut stream, &seg.bytes, written, limit).await;
    }
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
}

/// Write what fits under `limit`, returning how much was written.
async fn write_capped(stream: &mut TcpStream, bytes: &[u8], written: usize, limit: usize) -> usize {
    let room = limit.saturating_sub(written);
    if room == 0 {
        return 0;
    }
    let n = room.min(bytes.len());
    if stream.write_all(&bytes[..n]).await.is_err() {
        return 0;
    }
    n
}

/// Whether the buffered bytes already hold a full request (head complete, body at its Content-Length).
fn request_complete(buf: &[u8]) -> bool {
    let Some(head_end) = find(buf, b"\r\n\r\n") else {
        return false;
    };
    let head = &buf[..head_end];
    let Some(len) = content_length(head) else {
        return true;
    };
    buf.len() >= head_end + 4 + len
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn content_length(head: &[u8]) -> Option<usize> {
    let text = String::from_utf8_lossy(head);
    text.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case("content-length") {
            value.trim().parse().ok()
        } else {
            None
        }
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Unknown",
    }
}

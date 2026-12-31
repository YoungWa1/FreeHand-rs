//! Read-only web documents on a separate loopback origin, never on the authenticated application origin.
//!
//! Ported from `html_preview.py` (0.1.3): [`HtmlPreviews::url`] mints a grant for a document's folder and starts a
//! second listener on `127.0.0.1:0` the first time it is asked for one. The page embeds that origin in an iframe, so
//! a document the model wrote can run its own scripts without gaining the application origin's authority: the
//! handler refuses a foreign `Host`, serves only allow-listed suffixes under the granted folder, and sends a sandbox
//! CSP on every response.
//!
//! The listener is a plain [`std::net::TcpListener`] with a hand-written HTTP/1.1 response (the upstream handler is a
//! `BaseHTTPRequestHandler`): the protocol surface is one `GET`, and avoiding an async server here keeps the origin's
//! lifetime tied to the [`Hub`](crate::hub::Hub) that owns it.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// Constant-time equality for preview grant tokens.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut diff = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        diff |= usize::from(left.get(index).copied().unwrap_or(0) ^ right.get(index).copied().unwrap_or(0));
    }
    diff == 0
}

/// `html_preview.HTML_FILES`: the suffixes a document may be opened in the browser from.
pub const HTML_FILES: [&str; 2] = [".html", ".htm"];

/// `html_preview.TYPES`: the suffixes this origin serves, with their media types.
const TYPES: [(&str, &str); 22] = [
    (".html", "text/html; charset=utf-8"),
    (".htm", "text/html; charset=utf-8"),
    (".css", "text/css; charset=utf-8"),
    (".js", "text/javascript; charset=utf-8"),
    (".mjs", "text/javascript; charset=utf-8"),
    (".json", "application/json"),
    (".png", "image/png"),
    (".jpg", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".gif", "image/gif"),
    (".webp", "image/webp"),
    (".svg", "image/svg+xml"),
    (".ico", "image/x-icon"),
    (".avif", "image/avif"),
    (".woff", "font/woff"),
    (".woff2", "font/woff2"),
    (".ttf", "font/ttf"),
    (".otf", "font/otf"),
    (".mp4", "video/mp4"),
    (".webm", "video/webm"),
    (".mp3", "audio/mpeg"),
    (".wav", "audio/wav"),
];

/// `html_preview.ASSET_MAX`: 30 MB.
const ASSET_MAX: usize = 30_000_000;
/// `html_preview.HTMLPreviews.roots`: at most this many grants; the oldest is dropped (`if len(self.roots) >= 128`).
const MAX_GRANTS: usize = 128;
const GRANT_TTL: std::time::Duration = std::time::Duration::from_secs(3600);

struct Inner {
    /// Insertion-ordered grants, as Python's `dict` keeps them: a grant is `(token, folder, source)` where *source*
    /// is the server-issued address `http://127.0.0.1:<port>/<grant>/` its security policy names (0.2.2).
    roots: Mutex<Vec<(String, PathBuf, String, std::time::Instant)>>,
    addr: Mutex<Option<SocketAddr>>,
    stop: AtomicBool,
}

/// `html_preview.HTMLPreviews`: one lazily started preview origin per server process.
pub struct HtmlPreviews {
    inner: Arc<Inner>,
}

impl Default for HtmlPreviews {
    fn default() -> Self {
        Self::new()
    }
}

impl HtmlPreviews {
    pub fn new() -> Self {
        HtmlPreviews {
            inner: Arc::new(Inner {
                roots: Mutex::new(Vec::new()),
                addr: Mutex::new(None),
                stop: AtomicBool::new(false),
            }),
        }
    }

    /// The `http://127.0.0.1:<port>` origin the preview listener is (or becomes) reachable on. Starts the listener
    /// like [`HtmlPreviews::url`]: the page CSP needs the exact port in its `frame-src` (2026-12-23 security review M3).
    pub fn origin(&self) -> Option<String> {
        self.ensure_listener()
            .ok()
            .map(|addr| format!("http://127.0.0.1:{}", addr.port()))
    }

    /// `HTMLPreviews.url`: the address a document in *path*'s folder is served at, starting the listener on first use.
    ///
    /// Only the authenticated file routes mint a grant, and only after resolving the session's allowed roots.
    /// Fails with a sentence when the preview listener cannot start (X D11); previously the caller got a URL on
    /// port 0 that could never load.
    pub fn url(&self, path: &Path) -> Result<String, String> {
        let addr = self.ensure_listener()?;
        let root = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        let source = {
            let now = std::time::Instant::now();
            let mut roots = self.inner.roots.lock().unwrap_or_else(PoisonError::into_inner);
            roots.retain(|(_, _, _, at)| now.duration_since(*at) < GRANT_TTL);
            match roots.iter().position(|(_, folder, _, _)| folder == &root) {
                Some(index) => {
                    roots[index].3 = now;
                    roots[index].2.clone()
                }
                None => {
                    while roots.len() >= MAX_GRANTS {
                        if let Some((index, _)) = roots.iter().enumerate().min_by_key(|(_, (_, _, _, at))| *at) {
                            roots.remove(index);
                        } else {
                            break;
                        }
                    }
                    let grant = token_urlsafe(24);
                    // Only a server-issued address may appear in the preview's security policy.
                    let source = format!("http://127.0.0.1:{}/{grant}/", addr.port());
                    roots.push((grant, root, source.clone(), now));
                    source
                }
            }
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(format!("{source}{}", quote(&name)))
    }

    fn ensure_listener(&self) -> Result<SocketAddr, String> {
        let mut addr = self.inner.addr.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(addr) = *addr {
            return Ok(addr);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|error| format!("the local preview server could not start: {error}"))?;
        let bound = listener
            .local_addr()
            .map_err(|error| format!("the local preview server could not start: {error}"))?;
        let inner = Arc::clone(&self.inner);
        let port = bound.port();
        std::thread::Builder::new()
            .name("freehand-html-preview".to_string())
            .spawn(move || serve(inner, listener, port))
            .map_err(|error| format!("the local preview server could not start: {error}"))?;
        *addr = Some(bound);
        Ok(bound)
    }

    /// `HTMLPreviews.close`: stop accepting, forget every grant. Safe to call more than once.
    pub fn close(&self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        self.inner.roots.lock().unwrap_or_else(PoisonError::into_inner).clear();
        let addr = *self.inner.addr.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(addr) = addr {
            // Wake the blocking `accept` so the thread notices the flag before this process exits.
            let _ = TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(200));
        }
    }
}

impl Drop for HtmlPreviews {
    fn drop(&mut self) {
        self.close();
    }
}

/// The most connections served at once on the preview origin.
///
/// One browser page opens several (the document plus its css/js/images), so the floor has to be well above one;
/// the ceiling stops a local process from parking an unbounded number of idle sockets in `handle`'s read timeout.
const MAX_CONNECTIONS: usize = 32;

fn serve(inner: Arc<Inner>, listener: TcpListener, port: u16) {
    let live = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        if inner.stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(mut stream) = stream else { break };
        // A connection used to be handled inline on this thread: one client that connected and then stayed silent
        // held the whole origin for its 10 s read timeout, and every other request (including the same document's
        // own assets) queued behind it. Each connection now gets its own thread up to the cap above; over the cap
        // the request is refused at once instead of blocking the accept loop.
        if live.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
            const BUSY: &[u8] = b"HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain; charset=utf-8\r\n\
                Content-Length: 26\r\nCache-Control: no-store\r\nRetry-After: 1\r\nConnection: close\r\n\r\n\
                Too many open connections.";
            let _ = stream.write_all(BUSY);
            let _ = stream.flush();
            continue;
        }
        live.fetch_add(1, Ordering::SeqCst);
        let held = Arc::clone(&live);
        let worker_inner = Arc::clone(&inner);
        let spawned = std::thread::Builder::new()
            .name("freehand-html-preview-conn".to_string())
            .spawn(move || {
                handle(stream, &worker_inner, port);
                held.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            // No thread to be had (process at its thread limit): the connection was dropped without a reply and
            // the slot must not be leaked.
            live.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn handle(mut stream: TcpStream, inner: &Inner, port: u16) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => {
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") || request.len() > 65_536 {
                    break;
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&request);
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let mut host = String::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("host") {
                host = value.trim().to_string();
            }
        }
    }
    if method != "GET" {
        respond(
            &mut stream,
            501,
            b"Unsupported method ('GET' only).",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    }
    let expected = format!("127.0.0.1:{port}");
    if host != expected {
        respond(
            &mut stream,
            403,
            b"Not a local preview address.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    }
    let path = target.split(['?', '#']).next().unwrap_or(target);
    let decoded = unquote(path);
    let pieces: Vec<&str> = decoded.split('/').collect();
    let grant = if pieces.len() > 2 { pieces[1] } else { "" };
    let relative: &[&str] = if pieces.len() > 2 { &pieces[2..] } else { &[] };
    let found = {
        let now = std::time::Instant::now();
        let roots = inner.roots.lock().unwrap_or_else(PoisonError::into_inner);
        // 0.2.2.4: expired grants are not served even before the next `url()` prunes them, and the token compare
        // is constant-time like the main server's bearer check.
        roots
            .iter()
            .filter(|(_, _, _, at)| now.duration_since(*at) < GRANT_TTL)
            .find(|(token, _, _, _)| constant_time_eq(token.as_bytes(), grant.as_bytes()))
            .map(|(_, folder, source, _)| (folder.clone(), source.clone()))
    };
    let (root, source) = match found {
        Some((folder, source)) => (Some(folder), source),
        None => (None, "'none'".to_string()),
    };
    let bad = root.is_none()
        || relative.is_empty()
        || relative.iter().any(|piece| {
            piece.is_empty()
                || piece.starts_with('.')
                || piece.contains('\\')
                || piece.chars().any(|ch| (ch as u32) < 32)
        });
    if bad {
        respond(
            &mut stream,
            404,
            b"Preview file not found.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    }
    let Some(root) = root else {
        respond(
            &mut stream,
            404,
            b"Preview file not found.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    };
    let suffix = {
        let name = relative.last().copied().unwrap_or("");
        match name.rfind('.') {
            Some(at) => name[at..].to_lowercase(),
            None => String::new(),
        }
    };
    let Some((_, kind)) = TYPES.iter().find(|(suffix_type, _)| *suffix_type == suffix) else {
        respond(
            &mut stream,
            404,
            b"Preview file not found.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    };
    let mut candidate = root.clone();
    for piece in relative {
        candidate.push(piece);
    }
    let (Ok(candidate), Ok(resolved_root)) = (candidate.canonicalize(), root.canonicalize()) else {
        respond(
            &mut stream,
            404,
            b"Preview file not found.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    };
    // `root not in path.parents`: a symlink that leads out of the granted folder is not this folder's document.
    if !candidate.starts_with(&resolved_root) || !candidate.is_file() {
        respond(
            &mut stream,
            404,
            b"Preview file not found.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    }
    let Ok(size) = std::fs::metadata(&candidate).map(|meta| meta.len()) else {
        respond(
            &mut stream,
            404,
            b"Preview file not found.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    };
    if size > ASSET_MAX as u64 {
        respond(
            &mut stream,
            413,
            b"This preview asset is too large.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    }
    let Ok(file) = std::fs::File::open(&candidate) else {
        respond(
            &mut stream,
            404,
            b"Preview file not found.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    };
    let mut body = Vec::new();
    if file.take(ASSET_MAX as u64 + 1).read_to_end(&mut body).is_err() || body.len() > ASSET_MAX {
        respond(
            &mut stream,
            413,
            b"This preview asset is too large.",
            "text/plain; charset=utf-8",
            "'none'",
        );
        return;
    }
    respond(&mut stream, 200, &body, kind, &source);
}

/// `PreviewHandler.respond` (`html_preview.PreviewHandler.respond`): the headers are the origin's security boundary.
/// *source* is the stored server-issued address for a served grant, or `'none'` for every refusal.
fn respond(stream: &mut TcpStream, status: u16, body: &[u8], kind: &str, source: &str) {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Request Entity Too Large",
        _ => "Error",
    };
    let headers = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: sandbox allow-scripts; default-src 'none'; \
         script-src 'unsafe-inline' {source}; style-src 'unsafe-inline' {source}; img-src data: blob: {source}; \
         font-src data: {source}; media-src {source}; connect-src {source}; base-uri 'none'; form-action 'none'; \
         object-src 'none'\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(headers.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

/// `secrets.token_urlsafe(24)`: 24 random bytes, base64url without padding — 32 characters.
fn token_urlsafe(bytes: usize) -> String {
    use base64::Engine as _;
    let mut raw = vec![0u8; bytes];
    for byte in raw.iter_mut() {
        *byte = rand::random::<u8>();
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

/// `urllib.parse.quote(text, safe="")`: UTF-8 bytes, with only the RFC 3986 unreserved characters kept as they are.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        let keep = byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'.' | b'-' | b'~');
        if keep {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `urllib.parse.unquote`: percent-decoding, bytes kept together and decoded as UTF-8 with replacement.
fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut raw = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                raw.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        raw.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&raw).into_owned()
}

/// Re-exported so a route can tell whether a suffix may be opened in a browser without importing the constants.
pub fn is_html(path: &Path) -> bool {
    let suffix = path
        .extension()
        .and_then(|text| text.to_str())
        .map(|text| format!(".{}", text.to_ascii_lowercase()))
        .unwrap_or_default();
    HTML_FILES.contains(&suffix.as_str())
}

/// A test seam: the grants minted so far, for a test that cannot know the random token in a `preview_url`.
pub fn grants_for_test(previews: &HtmlPreviews) -> HashMap<String, PathBuf> {
    previews
        .inner
        .roots
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(grant, folder, _, _)| (grant.clone(), folder.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fetch(url: &str, path: Option<&str>) -> (u16, String, String) {
        let rest = url.strip_prefix("http://").expect("http url");
        let (authority, default_path) = match rest.split_once('/') {
            Some((authority, path)) => (authority, format!("/{path}")),
            None => (rest, "/".to_string()),
        };
        let path = path.map(str::to_string).unwrap_or(default_path);
        let mut stream = TcpStream::connect(authority).expect("connect preview origin");
        let request = format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).unwrap();
        let text = String::from_utf8_lossy(&reply).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        (status, head.to_string(), body.to_string())
    }

    #[test]
    fn preview_policy_is_bound_to_the_issued_address() {
        let root = std::env::temp_dir().join(format!("fh-preview-{}-{}", std::process::id(), token_urlsafe(6)));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("document.html"), "<p>hello</p>").unwrap();
        let previews = HtmlPreviews::new();
        let url = previews.url(&root.join("document.html")).expect("preview url");
        let source = url[..=url.rfind('/').unwrap()].to_string();
        let (status, head, body) = fetch(&url, None);
        assert_eq!(status, 200, "{head}");
        assert_eq!(body, "<p>hello</p>");
        assert!(head.contains(&format!("connect-src {source};")), "{head}");
        let missing = url.replacen("/document.html", "/missing.html", 1);
        let (status, head, _) = fetch(&missing, None);
        assert_eq!(status, 404, "{head}");
        assert!(head.contains("connect-src 'none';"), "{head}");
        let origin = format!(
            "http://{}",
            url.strip_prefix("http://").unwrap().split('/').next().unwrap()
        );
        let (status, head, _) = fetch(&format!("{origin}/unknown/document.html"), None);
        assert_eq!(status, 404, "{head}");
        assert!(head.contains("connect-src 'none';"), "{head}");
        previews.close();
        let _ = std::fs::remove_dir_all(&root);
    }
}

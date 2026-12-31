//! Loopback callback server for the ChatGPT browser sign-in (`auth._Callback`).

use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use super::helpers::{parse_query, split_target};
use super::read_request::read_request;
use super::{AuthError, CALLBACK_PATH, MAX_CALLBACK_CONNECTIONS};

/// One callback the browser made with the expected `state`.
#[derive(Debug, Clone)]
pub struct CallbackResult {
    query: Vec<(String, String)>,
    /// The page the server answered with (200 or 400).
    pub status: u16,
    /// The page's `<p>` text.
    pub text: String,
}

impl CallbackResult {
    /// `{k: v[0]}[name]`: the first value for a query name, non-empty.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// `auth._Callback`: a `127.0.0.1` listener started before the browser opens.
pub struct CallbackServer {
    port: u16,
    redirect_uri: String,
    result: Receiver<CallbackResult>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl CallbackServer {
    /// Bind the requested port, falling back to a system-assigned one when it is taken (`auth._Callback.__init__.Handler._page`).
    ///
    /// Only the port may vary: the address is always `127.0.0.1`, never `localhost`, because a browser may resolve
    /// that to `::1` and the IPv4 listener would then never see the callback (`auth._Callback.__init__.Handler._page`).
    pub fn bind(port: u16, state: String) -> Result<Self, AuthError> {
        let listener = match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => listener,
            Err(_) if port != 0 => TcpListener::bind(("127.0.0.1", 0)).map_err(|err| {
                AuthError::new(format!(
                    "could not listen on 127.0.0.1 for the sign-in callback ({err})"
                ))
            })?,
            Err(err) => {
                return Err(AuthError::new(format!(
                    "could not listen on 127.0.0.1 for the sign-in callback ({err})"
                )))
            }
        };
        let port = listener
            .local_addr()
            .map_err(|err| AuthError::new(format!("could not read the callback's port ({err})")))?
            .port();
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, result) = mpsc::channel();
        let worker_stop = Arc::clone(&stop);
        let worker_state = state.clone();
        let worker = std::thread::spawn(move || serve(listener, worker_state, worker_stop, sender));
        Ok(CallbackServer {
            port,
            redirect_uri: format!("http://127.0.0.1:{port}{CALLBACK_PATH}"),
            result,
            stop,
            worker: Some(worker),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// `http://127.0.0.1:{actual port}/auth/callback`, the value both the authorize URL and the token exchange use.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Wait for a callback with the expected `state`, up to `timeout` (`cb.done.wait(timeout)`).
    pub fn wait(&self, timeout: Duration) -> Result<CallbackResult, AuthError> {
        match self.result.recv_timeout(timeout) {
            Ok(result) => Ok(result),
            Err(RecvTimeoutError::Timeout) => Err(AuthError::new("timed out waiting for the browser sign-in")),
            Err(RecvTimeoutError::Disconnected) => {
                Err(AuthError::new("the sign-in callback server stopped unexpectedly"))
            }
        }
    }
}

impl Drop for CallbackServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Answer loopback connections until the server is stopped. Only a callback whose `state` matches produces a
/// result; every other request is answered and the loop keeps going, which is what lets `/favicon.ico` arrive
/// before the callback without swallowing it (`auth._apply_token_response`).
///
/// Each connection is handled on its own short thread (bounded by [`MAX_CALLBACK_CONNECTIONS`]) so a silent local
/// connection cannot block the accept loop for its read timeout (R7-19).
fn serve(listener: TcpListener, state: String, stop: Arc<AtomicBool>, sender: mpsc::Sender<CallbackResult>) {
    let _ = listener.set_nonblocking(true);
    let active = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                if active.load(Ordering::SeqCst) >= MAX_CALLBACK_CONNECTIONS {
                    drop(stream);
                    continue;
                }
                active.fetch_add(1, Ordering::SeqCst);
                let thread_state = state.clone();
                let thread_sender = sender.clone();
                let thread_active = Arc::clone(&active);
                let spawned = std::thread::Builder::new()
                    .name("freehand-oauth-callback".to_string())
                    .spawn(move || {
                        if let Some(result) = handle_connection(stream, &thread_state) {
                            let _ = thread_sender.send(result);
                        }
                        thread_active.fetch_sub(1, Ordering::SeqCst);
                    });
                if spawned.is_err() {
                    active.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
    }
}

/// Read one HTTP/1.x request, decide the page, answer it, and return the callback when the state matched.
pub(super) fn handle_connection(mut stream: TcpStream, state: &str) -> Option<CallbackResult> {
    let request = read_request(&mut stream)?;
    let first_line = request.lines().next().unwrap_or_default();
    let mut words = first_line.split_whitespace();
    let method = words.next().unwrap_or_default();
    let target = words.next().unwrap_or_default();
    if method != "GET" {
        // Upstream's BaseHTTPRequestHandler only implements do_GET; every other method is not this server's job.
        crate::oauth_close::reply(stream, page(404, "Not Found", "Not found."));
        return None;
    }
    let (path, query) = split_target(target);
    if path != CALLBACK_PATH {
        crate::oauth_close::reply(stream, page(404, "Not Found", "Not found."));
        return None;
    }
    let mut pairs = parse_query(&query);
    let found = |pairs: &Vec<(String, String)>, name: &str| {
        pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    if found(&pairs, "state").as_deref() != Some(state) {
        let text = "This sign-in link does not match the pending Freehand sign-in.";
        crate::oauth_close::reply(stream, page(400, "Bad Request", text));
        return None;
    }
    let (status, text) = if found(&pairs, "error").is_some() {
        (400, "ChatGPT was not connected. You can close this window.")
    } else if found(&pairs, "code").is_none() {
        // `login` reads `result["error"]`, so a missing code is rewritten into the same my-outcome key
        // (`auth.login`).
        pairs.push(("error".to_string(), "missing_code".to_string()));
        (400, "The callback did not contain an authorization code.")
    } else {
        (
            200,
            "You can close this window. Return to Freehand to check your sign-in status.",
        )
    };
    crate::oauth_close::reply(stream, page(status, reason(status), text));
    Some(CallbackResult {
        query: pairs,
        status,
        text: text.to_string(),
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    }
}

/// The literal page upstream writes (`auth._apply_token_response`); the body text is the only variable part.
fn page(status: u16, reason: &str, text: &str) -> Vec<u8> {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Freehand</title>\
         <body style='font-family:system-ui;padding:3em'><p>{text}</p></body>"
    );
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut response = head.into_bytes();
    response.extend_from_slice(body.as_bytes());
    response
}

//! Request-head reading for the OAuth loopback callback (idle + total timeouts, R7-19).

use std::io::Read;
use std::net::TcpStream;
use std::time::{Duration, Instant};

use super::{CALLBACK_HEAD_TIMEOUT, CALLBACK_READ_TIMEOUT};

/// Read up to the end of the request's headers. A browser may keep the connection open, so the head is what
/// decides when the request is complete.
///
/// A connection that opens but never sends a complete head (a browser preconnect, or a client descheduled under load)
/// is dropped without a response. Answering it with `404 Not found.` used to leave that 404 queued on the socket, so
/// the real callback sent on the same connection read `404` instead of its `200` page — the intermittent
/// `oauth_login` failure under parallel test load.
///
/// Both a per-read idle timeout and a total deadline bound the read: a local peer that trickles one byte at a
/// time can no longer hold the connection (R7-19).
pub(super) fn read_request(stream: &mut TcpStream) -> Option<String> {
    read_request_with_timeout(stream, CALLBACK_READ_TIMEOUT, CALLBACK_HEAD_TIMEOUT)
}

pub(super) fn read_request_with_timeout(stream: &mut TcpStream, idle: Duration, total: Duration) -> Option<String> {
    let deadline = Instant::now() + total;
    let mut data = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let remaining = deadline - now;
        let _ = stream.set_read_timeout(Some(idle.min(remaining)));
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                data.extend_from_slice(&buffer[..count]);
                if data.windows(4).any(|window| window == b"\r\n\r\n") || data.len() > 16 * 1024 {
                    break;
                }
                if Instant::now() >= deadline {
                    return None;
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return None;
            }
            Err(_) => return None,
        }
    }
    if data.is_empty() {
        return None;
    }
    String::from_utf8(data).ok()
}
